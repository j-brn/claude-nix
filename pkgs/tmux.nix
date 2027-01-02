# The jail's tmux and its checked configurations.
{ pkgs, programOnly }:
let
  inherit (pkgs) lib;

  # Without sixel the server parses less of what the jail prints.
  # A program's palette query is not passed on to the terminal: tmux types a late reply that arrives in
  # parts into the active pane, which can be the host shell. tmux's own colour queries still go out.
  jail-tmux = (pkgs.tmux.override { withSixel = false; }).overrideAttrs (old: {
    postPatch = (old.postPatch or "") + ''
      substituteInPlace input.c --replace-fail 'input_add_request(ictx, INPUT_REQUEST_PALETTE, idx);' ""
    '';
  });

  jailTmuxConf = pkgs.replaceVars ../tools/jail-tmux.conf {
    env = "${pkgs.coreutils}/bin/env";
    timeout = "${pkgs.coreutils}/bin/timeout";
    pasteImage = "${claude-paste-image}/bin/claude-paste-image";
    copy = pkgs.writeShellScript "claude-copy" ''
      exec ${programOnly "claude-copy"}/bin/claude-copy --tmux ${jail-tmux}/bin/tmux "$@"
    '';
  };

  # The script tools/<name>.sh as a program, built only when its test passes.
  testedScript = { name, runtimeInputs ? [ ], testInputs }: let
    script = pkgs.writeShellApplication {
      inherit name runtimeInputs;
      text = builtins.readFile ../tools/${name}.sh;
    };
  in pkgs.runCommand "${name}-checked" { nativeBuildInputs = testInputs; } ''
    ${pkgs.bash}/bin/bash ${../tools/${name}.test.sh} ${lib.getExe script}
    mkdir -p -- "$out/bin"
    ln -s -- ${lib.getExe script} "$out/bin/"
  '';

  claude-unlock = testedScript {
    name = "claude-unlock";
    testInputs = [ pkgs.util-linux ];
  };

  claude-unlock-wait = testedScript {
    name = "claude-unlock-wait";
    runtimeInputs = [ jail-tmux pkgs.coreutils ];
    testInputs = [ jail-tmux ];
  };

  claude-paste-image = testedScript {
    name = "claude-paste-image";
    runtimeInputs = [ jail-tmux pkgs.coreutils pkgs.findutils pkgs.gnugrep pkgs.openssh pkgs.wl-clipboard ];
    testInputs = [ jail-tmux ];
  };

  unlockKey = ''if-shell -F "#{@claude-unlock}" { run-shell -C "display-popup -E -d / -w 80% -h 60% -T ' Unlock on the host, not the jail ' -- ${pkgs.coreutils}/bin/env -i #{@claude-unlock-env}TERM=tmux-256color '#{@claude-unlock}'" } { send-keys F7 }'';
  offerKey = ''if-shell -F "#{@claude-offer}" { run-shell -C "display-popup -E -d / -w 90% -h 80% -T ' Usage resets, on the host, not the jail ' -- ${pkgs.coreutils}/bin/env -i #{@claude-unlock-env}TERM=tmux-256color '#{@claude-offer}'" } { send-keys F6 }'';
  claudePid = "#{P:#{?#{==:#{pane_id},#{@claude-pane}},#{pane_pid},}}";
  copyKey = ''if-shell -F "${claudePid}" { run-shell -C "display-popup -E -d / -w 90% -h 80% -T ' Copy from the last answers, on the host, not the jail ' -- ${pkgs.coreutils}/bin/env -i #{@claude-unlock-env}TERM=tmux-256color TMUX=#{q:socket_path},#{pid},#{s/^.//:session_id} '#{@claude-copy}' #{client_pid} ${claudePid}" } { send-keys F5 }'';
  pasteKey = ''if-shell -F "#{&&:#{==:#{pane_id},#{@claude-pane}},#{!:#{pane_in_mode}}}" { if-shell "! ${pkgs.coreutils}/bin/timeout -s KILL 0.7 ${pkgs.coreutils}/bin/env -i #{@claude-unlock-env}TMUX=\"\$TMUX\" \"#{@claude-paste-image}\" key #{client_pid} #{pane_id} </dev/null >/dev/null" { send-keys C-v } } { send-keys C-v }'';
  hostShellKey = ''if-shell -F "#{@claude-pane}" { if-shell -F "#{==:#{window_index},0}" { if-shell -F "#{P:#{@host-shell}}" { run-shell -C "select-pane -Z -t '#{?@host-shell,#{@claude-pane},#{P:#{?@host-shell,#{pane_id},}}}'" } { run-shell -C "set-option -p -t '#{@claude-pane}' remain-on-exit on ; set-option -p -t '#{@claude-pane}' remain-on-exit-format ''' ; select-pane -t '#{@claude-pane}'" ; split-window -l "40%" /bin/sh -c "unset PWD; exec /bin/sh -c \"$0\"" "\numask 022\nif [ \"\$PWD\" != \"\$CLAUDE_JAIL_DIR\" ]; then\ncd || cd /\n\nprintf \"\\033[H\\033[JThe launch directory is gone or was replaced; this shell starts in %s.\\n\" \"\$PWD\"\nfi\nunset PWD OLDPWD TMUX TMUX_PANE CLAUDE_JAIL_DIR CLAUDE_JAIL_TMUX CLAUDE_JAIL_ARGS CLAUDE_PROMPT_DISPLAY CLAUDE_PROMPT_ORIGIN\n\nunset $(env | grep -o \"^CLAUDE_JAIL_PASS_LD_[A-Za-z0-9_]*\")\nexec \"\$SHELL\"\n" ; set-option -p @host-shell 1 ; set-option -w pane-border-status top } ; if-shell -F "#{!=:#{window_zoomed_flag},#{e|<:#{window_width},100}}" { resize-pane -Z } } { send-keys F9 } }'';
  paneEnd = ''run-shell -C "#{S:#{?#{==:#{@claude-pane},#{hook_pane}},kill-session -t #{session_id} ;,#{W:#{?#{P:#{@host-shell}},,set-option -wu -t #{window_id} pane-border-status ;}}}}"'';

  # A server started with -f carries on past a line it rejects; source-file exits 1 on it.
  # show-hooks lists every hook name, so the names without commands are dropped.
  checkedTmuxConf = name: conf: expected: pkgs.runCommand name { nativeBuildInputs = [ jail-tmux pkgs.util-linux ]; } ''
    tmux -S "$TMPDIR/s" -f /dev/null start-server \; source-file ${conf}
    keys=$(tmux -S "$TMPDIR/t" -f ${conf} start-server \; list-keys \; show-hooks -g \; show-hooks -gw | sed '/^[a-z-]*$/d' | tr -s ' ')
    expected=${lib.escapeShellArg expected}
    [[ "$keys" == "$expected" ]] || { echo "key bindings and hooks: $keys (expected: $expected)" >&2; exit 1; }
    ${pkgs.bash}/bin/bash ${../tools/jail-tmux.test.sh} ${conf} ${claude-unlock}/bin/claude-unlock
    cp -- ${conf} "$out"
  '';
  metaTmuxConf = let conf = pkgs.concatText "claude-jail-meta-tmux.conf" [ jailTmuxConf ../tools/jail-meta-tmux.conf ];
    in pkgs.runCommand "claude-jail-meta-tmux-tested.conf" { nativeBuildInputs = [ jail-tmux pkgs.util-linux ]; } ''
      ${pkgs.bash}/bin/bash ${../tools/jail-meta-tmux.test.sh} ${conf} ${claude-unlock}/bin/claude-unlock
      cp -- ${conf} "$out"
    '';
in {
  inherit claude-paste-image claude-unlock claude-unlock-wait jail-tmux;

  jail-tmux-conf = checkedTmuxConf "claude-jail-tmux.conf" jailTmuxConf ''
    bind-key -T copy-mode MouseUp1Pane send-keys -X cancel
    bind-key -T copy-mode MouseDrag1Pane send-keys -X begin-selection
    bind-key -T copy-mode MouseDragEnd1Pane send-keys -X copy-selection-and-cancel
    bind-key -T copy-mode WheelDownPane send-keys -X -N 5 scroll-down
    bind-key -T copy-mode WheelUpPane send-keys -X -N 5 scroll-up
    bind-key -T root F5 ${copyKey}
    bind-key -T root F6 ${offerKey}
    bind-key -T root F7 ${unlockKey}
    bind-key -T root F8 detach-client
    bind-key -T root F9 ${hostShellKey}
    bind-key -T root MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
    bind-key -T root MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -M }
    bind-key -T root WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
    bind-key -T root C-v ${pasteKey}
    pane-died[0] ${paneEnd}
    pane-exited[0] ${paneEnd}'';
  jail-task-tmux-conf = checkedTmuxConf "claude-jail-task-tmux.conf"
    (pkgs.concatText "claude-jail-task-tmux.conf" [ jailTmuxConf ../tools/jail-task-tmux.conf ])
    ''
      bind-key -T copy-mode MouseUp1Pane send-keys -X cancel
      bind-key -T copy-mode MouseDrag1Pane send-keys -X begin-selection
      bind-key -T copy-mode MouseDragEnd1Pane send-keys -X copy-selection-and-cancel
      bind-key -T copy-mode WheelDownPane send-keys -X -N 5 scroll-down
      bind-key -T copy-mode WheelUpPane send-keys -X -N 5 scroll-up
      bind-key -T prefix d detach-client
      bind-key -T prefix n switch-client -n
      bind-key -T prefix p switch-client -p
      bind-key -T root F5 ${copyKey}
      bind-key -T root F6 ${offerKey}
      bind-key -T root F7 ${unlockKey}
      bind-key -T root F8 detach-client
      bind-key -T root F9 ${hostShellKey}
      bind-key -T root MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
      bind-key -T root MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -M }
      bind-key -T root WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
      bind-key -T root C-v ${pasteKey}
      pane-died[0] ${paneEnd}
      pane-exited[0] ${paneEnd}'';
  # list-keys prints every table and show-hooks every global hook, so any other binding, in root
  # or elsewhere, or any other hook fails the check.
  jail-meta-tmux-conf = checkedTmuxConf "claude-jail-meta-tmux.conf" metaTmuxConf
    ''
      bind-key -T copy-mode MouseUp1Pane send-keys -X cancel
      bind-key -T copy-mode MouseDrag1Pane send-keys -X begin-selection
      bind-key -T copy-mode MouseDragEnd1Pane send-keys -X copy-selection-and-cancel
      bind-key -T copy-mode WheelDownPane send-keys -X -N 5 scroll-down
      bind-key -T copy-mode WheelUpPane send-keys -X -N 5 scroll-up
      bind-key -T meta F5 ${copyKey}
      bind-key -T meta F6 ${offerKey}
      bind-key -T meta F7 ${unlockKey}
      bind-key -T meta F8 detach-client
      bind-key -T meta F9 ${hostShellKey}
      bind-key -T meta F10 if-shell -F "#{&&:#{==:#{window_index},0},#{!=:#{@task},}}" { if-shell -F "#{P:#{?#{==:#{pane_id},#{@panel}},1,}}" { if-shell -F "#{window_zoomed_flag}" { resize-pane -Z } { run-shell -C "kill-pane -t '#{@panel}' ; #{?#{&&:#{P:#{@host-shell}},#{e|<:#{window_width},100}},resize-pane -Z -t :0,}" ; set-option @panel hidden } } { run-shell -C "if -F -t :0 '##{!:##{P:##{?##{==:##{pane_id},##{@panel}},1,}}}' { split-window -h -f -d -l #{?#{e|<:#{window_width},120},36,#{?#{e|>:#{window_width},200},60,30%}} -t '#{@claude-pane}' -- '#{@claude-task}' panel --tmux '#{@tmux}' '#{@task}' ; select-pane -d -t ':0.{right}' ; set-option -F -t ':0.{right}' @panel '##{pane_id}' }" } }
      bind-key -T meta F11 if-shell -F "#{!=:#{window_index},0}" { kill-window -t :1 } \; wait-for -S claude-task-draw
      bind-key -T meta F12 if-shell -F "#{!=:#{@next},}" { if-shell -F "#{==:#{session_windows},1}" { run-shell -C "new-window -t :1 -- '#{@claude-task}' view --tmux '#{@tmux}' '#{@task}' '#{@next}' ; set-option -w -t :1 remain-on-exit on" } { run-shell -C "respawn-window -k -t :1 -- '#{@claude-task}' view --tmux '#{@tmux}' '#{@task}' '#{@next}'" } } { if-shell -F "#{!=:#{window_index},0}" { kill-window -t :1 } } \; wait-for -S claude-task-draw
      bind-key -T meta MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
      bind-key -T meta MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on},#{!=:#{window_index},0}}" { send-keys -M } { copy-mode -M }
      bind-key -T meta WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on},#{!=:#{window_index},0}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
      bind-key -T meta C-v ${pasteKey}
      bind-key -T root F5 ${copyKey}
      bind-key -T root F6 ${offerKey}
      bind-key -T root F7 ${unlockKey}
      bind-key -T root F8 detach-client
      bind-key -T root F9 ${hostShellKey}
      bind-key -T root MouseDown1Pane if-shell -F "#{!:#{pane_input_off}}" { select-pane ; send-keys -M }
      bind-key -T root MouseDrag1Pane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -M }
      bind-key -T root WheelUpPane if-shell -F "#{||:#{mouse_any_flag},#{alternate_on}}" { send-keys -M } { copy-mode -e ; send-keys -X -N 5 scroll-up }
      bind-key -T root C-v ${pasteKey}
      client-attached[0] if-shell -F "#{!=:#{session_windows},1}" { if-shell -F -t :1 "#{!:#{pane_dead}}" { respawn-window -k -t :1 } }
      client-detached[0] if-shell -F "#{==:#{L:x},}" { run-shell -C "#{S:#{?#{!=:#{session_windows},1},kill-window -t #{session_id}:1 ;,}}" ; wait-for -S claude-task-draw }
      pane-died[0] ${paneEnd}
      pane-exited[0] ${paneEnd}
      window-resized[0] if-shell -F "#{&&:#{==:#{window_index},0},#{!=:#{@task},}}" { if-shell -F "#{P:#{?#{==:#{pane_id},#{@panel}},1,}}" { if-shell -F "#{e|<:#{window_width},120}" { run-shell -C "kill-pane -t '#{@panel}' ; #{?#{&&:#{P:#{@host-shell}},#{e|<:#{window_width},100}},resize-pane -Z -t :0,}" } { run-shell -C "resize-pane -t '#{@panel}' -x #{?#{e|<:#{window_width},120},36,#{?#{e|>:#{window_width},200},60,30%}}" } } { if-shell -F "#{&&:#{e|>=:#{window_width},120},#{!=:#{@panel},hidden}}" { run-shell -C "if -F -t :0 '##{!:##{P:##{?##{==:##{pane_id},##{@panel}},1,}}}' { split-window -h -f -d -l #{?#{e|<:#{window_width},120},36,#{?#{e|>:#{window_width},200},60,30%}} -t '#{@claude-pane}' -- '#{@claude-task}' panel --tmux '#{@tmux}' '#{@task}' ; select-pane -d -t ':0.{right}' ; set-option -F -t ':0.{right}' @panel '##{pane_id}' }" } } }'';
}
