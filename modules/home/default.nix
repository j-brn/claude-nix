# The mechanism module: the jail launcher and the host services it relies on, free of personal choices.
{ inputs }:
{ config, lib, pkgs, ... }:
let
  inherit (lib) mkOption types;
  cfg = config.claude;
  json = pkgs.formats.json { };
  net = import ../../lib/net.nix cfg.net;
  timeouts = import ../../lib/prompt-timeout.nix;
  memSync = if cfg.memSync.enable then {
    port = net.memSyncPort;
    dataDir = "${config.home.homeDirectory}/.claude-mem";
    inherit (cfg.memSync) excludeProjects;
  } else null;
  review = if cfg.review.enable then {
    port = net.reviewPort;
    inherit (cfg.review) url frameUrl localOnly;
  } else null;
  p = import ../../pkgs { inherit pkgs inputs net; inherit (cfg.jail) promptTimeout; claude-code = cfg.package; inherit memSync review; };
  # Placed between double quotes in the launcher script.
  quotable = types.strMatching "[^\"$`\\\\\n]*";
  identifier = "[A-Za-z_][A-Za-z0-9_]*";
  hostOrOwner = "[A-Za-z0-9._-]+";

  claude-code = cfg.package;
  loop = cfg.jail.sessionLoop;
  phraseFile = cfg.jail.unlockPhraseFile;

  resolveDir = pkgs.runCommand "claude-jail-resolve" { } ''
    mkdir -- "$out"
    echo "nameserver ${cfg.net.dnsForward}" >"$out/stub-resolv.conf"
    cp -- "$out/stub-resolv.conf" "$out/resolv.conf"
  '';
  jailKnownHosts = pkgs.writeText "claude-jail-known_hosts" (lib.concatLines cfg.jail.knownHosts);
  jailSshConfig = pkgs.writeText "claude-jail-ssh_config" ''
    Host *
      GlobalKnownHostsFile ${jailKnownHosts}
      UserKnownHostsFile /dev/null
      StrictHostKeyChecking yes
      Ciphers chacha20-poly1305@openssh.com,aes256-gcm@openssh.com,aes256-ctr,aes192-ctr,aes128-gcm@openssh.com,aes128-ctr
      KexAlgorithms curve25519-sha256@libssh.org,curve25519-sha256,diffie-hellman-group-exchange-sha256,diffie-hellman-group16-sha512,diffie-hellman-group18-sha512
      MACs hmac-sha2-512-etm@openssh.com,hmac-sha2-256-etm@openssh.com,hmac-sha2-512,hmac-sha2-256
      HostKeyAlgorithms ssh-ed25519,rsa-sha2-512,rsa-sha2-256
  '';

  defaults = json.generate "claude-code-settings-defaults.json" cfg.settingsDefaults;

  layer = json.generate "claude-code-settings-layer.json" cfg.settings;
  context = config.programs.claude-code.context;
  contextFile = if lib.isString context then pkgs.writeText "CLAUDE.md" context else context;

  # claude-jail attaches pasta only after the unit has its netns, so claude and the command of a job wait for the default route.
  # The trap is for a job, where this is process 1 and would ignore a stop.
  waitForRoute = pkgs.writeShellScript "claude-wait-for-route" ''
    set -euo pipefail
    trap 'exit 143' TERM

    i=0

    until ${pkgs.gnugrep}/bin/grep -q $'^[^\t]*\t00000000\t' /proc/net/route; do
      (( ++i < 50 )) || { printf '%s\n' "Fatal: no default route in the jail after 10 s." >&2; exit 1; }
      ${pkgs.coreutils}/bin/sleep 0.2
    done

    exec "$@"
  '';

  claudeWithLoop = pkgs.symlinkJoin {
    name = "claude-code-${claude-code.version}";
    paths = [ claude-code ];
    inherit (claude-code) version meta;
    postBuild = ''
      mv -- "$out/bin/claude" "$out/bin/.claude-wrapped"
      cat >"$out/bin/claude" <<EOF
      #! ${pkgs.bash}/bin/bash
      set -euo pipefail

      err() {
        printf '%s\n' "\$*" >&2
      }

      ${waitForRoute}

      if [[ -n "\''${CLAUDE_GATEWAY_KEY_FILE:-}" ]]; then
        ANTHROPIC_AUTH_TOKEN=\$(<"\$CLAUDE_GATEWAY_KEY_FILE")
        [[ "\$ANTHROPIC_AUTH_TOKEN" =~ ^[0-9a-f]{64}\$ ]] || { err "Fatal: gateway key is malformed."; exit 1; }
        # The session authenticates with the gateway key, so claude.ai connectors cannot work and only add a notice.
        export ANTHROPIC_AUTH_TOKEN ENABLE_CLAUDEAI_MCP_SERVERS=false
      fi
      ${lib.optionalString (loop != null) "CLAUDE_HANDOFF_CLAUDE=$out/bin/.claude-wrapped "}exec -a "\$0" "${if loop == null then "$out/bin/.claude-wrapped" else loop}" "\$@"
      EOF
      chmod +x -- "$out/bin/claude"
    '';
  };

  # Each program goes through a script, so that tmux parses nothing but a store path.
  withPrograms = conf: if cfg.jail.sshAgentUnlock == null && !cfg.gateway.watch.enable then conf else pkgs.concatText conf.name (
    [ conf ]
    ++ lib.optional (cfg.jail.sshAgentUnlock != null) (pkgs.writeText "claude-unlock.conf" ''
      set -g @claude-unlock '${pkgs.writeShellScript "claude-unlock" ''
        exec ${p.claude-unlock}/bin/claude-unlock ${lib.escapeShellArg "${cfg.jail.sshAgentUnlock}"}
      ''}'
    '')
    ++ lib.optional cfg.gateway.watch.enable (pkgs.writeText "claude-offer.conf" ''
      set -g @claude-offer '${pkgs.writeShellScript "claude-offer" "exec ${p.claude-gateway}/bin/claude-gateway offer"}'
    '')
  );

  # GH_TOKEN only stops gh from asking for a login; the proxy on the socket replaces it.
  gh = pkgs.writeShellApplication {
    name = "gh";
    runtimeEnv = {
      GH_CONFIG_DIR = "${pkgs.writeTextDir "config.yml" ''
        version: "1"
        http_unix_socket: ${builtins.toJSON "${config.home.homeDirectory}/.local/state/claude-gh/sock"}
      ''}";
      GH_TOKEN = "github_pat_added_by_the_proxy_on_the_host";
    };
    text = ''
      exec ${lib.getExe pkgs.gh} "$@"
    '';
  };
  githubClients = lib.optional cfg.gh.enable gh ++ lib.optional cfg.githubMcp.enable p.claude-github;

  jailConfig = {
    pasta = "/run/wrappers/bin/claude-pasta";
    socat = "${pkgs.socat}/bin/socat";
    nsenter = "${pkgs.util-linux}/bin/nsenter";
    systemctl = "${pkgs.systemd}/bin/systemctl";
    systemdRun = "${pkgs.systemd}/bin/systemd-run";
    systemdCat = "${pkgs.systemd}/bin/systemd-cat";
    setsid = "${pkgs.util-linux}/bin/setsid";
    resolveDir = "${resolveDir}";
    sshConfig = "${jailSshConfig}";
    knownHosts = "${jailKnownHosts}";
    claude = "${claudeWithLoop}/bin/claude";
    waitForRoute = "${waitForRoute}";
    hostRunBin = "${if githubClients == [ ] then p.host-run else pkgs.symlinkJoin { name = "claude-session-bin"; paths = [ p.host-run ] ++ githubClients; }}/bin";
    pythonBin = "${pkgs.linkFarm "claude-jail-python" { python3 = "${pkgs.python3}/bin/python3"; }}";
    zenity = "${pkgs.zenity}/bin/zenity";
    tmux = "${p.jail-tmux}/bin/tmux";
    tmuxConf = "${withPrograms p.jail-tmux-conf}";
    bash = "${pkgs.bash}/bin/bash";
    vim = "${pkgs.vim}/bin/vim";
    sshFilter = "${p.claude-tools}/bin/ssh-filter";
    hostExec = "${p.claude-tools}/bin/host-exec";
    githubMcp = if cfg.githubMcp.enable then "${p.claude-tools}/bin/github-mcp-filter" else null;
    inherit (net) forwardTcp dnsForward gatewayPort;
    ssh = "${pkgs.openssh}/bin/ssh";
    gitSsh = "${p.claude-git-ssh}/bin/claude-git-ssh";
    httpsFetch = httpsFetchConfig;
    gatewayDefault = cfg.gateway.default;
    gatewayReport = cfg.gateway.watch.enable || cfg.gateway.stats.enable;
    gh = cfg.gh.enable;
    inherit (cfg.jail) env passEnv sshAgentMode sshAgentUnlock unlockPhraseFile sshFetchMode hostExecMode promptMode promptTimeout;
    inherit (cfg) projectsDir;
    extraBindPaths = lib.unique cfg.jail.extraBindPaths;
    presets = {
      anthropic = { inherit (cfg.jail.presets.anthropic) env; gateway = false; };
    } // lib.optionalAttrs (cfg.hetzner.keyFile != null) {
      hetzner = { inherit (cfg.jail.presets.hetzner) env; gateway = true; };
    };
    # The launcher refuses other ~/.claude.json mcpServers; the IDEs write entries for their own ports there.
    allowedMcpServers = lib.mapAttrs (_: ide: map (port: {
      type = "http";
      url = "http://127.0.0.1:${toString port}/stream";
    }) [ ide.port ide.upstream ]) cfg.net.ideMcp;
  };

  # The jail is outermost, so the launcher loop restarts claude in the same sandbox.
  # The version stays visible so the module's version gates keep working.
  claudeJailed =
    (pkgs.writeShellApplication {
      name = "claude";
      text = ''
        exec ${p.claude-tools}/bin/claude-jail ${json.generate "claude-jail.json" jailConfig} "$@"
      '';
    }).overrideAttrs
      (_: { inherit (claude-code) version; });

  taskConfig = json.generate "claude-task.json" {
    claude = "${claudeJailed}/bin/claude";
    tmux = "${p.jail-tmux}/bin/tmux";
    tmuxConf = "${withPrograms p.jail-meta-tmux-conf}";
    childTmuxConf = "${withPrograms p.jail-task-tmux-conf}";
    systemctl = "${pkgs.systemd}/bin/systemctl";
    systemdCat = "${pkgs.systemd}/bin/systemd-cat";
    zenity = "${pkgs.zenity}/bin/zenity";
    taskLaunchBin = "${p.task-launch}/bin";
    inherit (cfg) projectsDir;
    inherit (cfg.jail) promptMode promptTimeout;
    startTimeout = 30;
  };

  claudeMeta = pkgs.writeShellApplication {
    name = "claude-meta";
    text = ''
      exec ${p.claude-tools}/bin/claude-task start ${taskConfig} "$@"
    '';
  };

  claudeAttach = pkgs.writeShellApplication {
    name = "claude-attach";
    text = ''
      exec ${p.claude-tools}/bin/claude-task attach ${taskConfig} "$@"
    '';
  };

  # Identity pushInsteadOf rules keep pushes on the SSH URL that insteadOf would rewrite.
  httpsFetchRules = host: value:
    let
      scp = "git@${host}:";
      ssh = "ssh://git@${host}/";
      rewrite = path: [
        { key = "url.https://${host}/${path}.insteadOf"; value = "${scp}${path}"; }
        { key = "url.https://${host}/${path}.insteadOf"; value = "${ssh}${path}"; }
        { key = "url.${scp}${path}.pushInsteadOf"; value = "${scp}${path}"; }
        { key = "url.${ssh}${path}.pushInsteadOf"; value = "${ssh}${path}"; }
      ];
      # Git applies the longest matching prefix, so these identity rules beat the host-wide rewrite.
      keep = entry: let path = if lib.hasInfix "/" entry then entry else "${entry}/"; in [
        { key = "url.${scp}${path}.insteadOf"; value = "${scp}${path}"; }
        { key = "url.${ssh}${path}.insteadOf"; value = "${ssh}${path}"; }
      ];
    in
      if lib.isList value then lib.concatMap (owner: rewrite "${owner}/") value
      else rewrite "" ++ lib.concatMap keep value.except;

  # Mirrors known_hosts() of ssh-filter, so the split below matches the hosts the relay serves.
  knownHostNames = lib.concatMap (line:
    let fields = lib.filter (field: lib.isString field && field != "") (builtins.split "[[:space:]]+" line); in
    if lib.length fields < 3 || builtins.match "[#@|].*" (lib.head fields) != null
      || builtins.match "([A-Za-z0-9+/]{4})*([A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?" (lib.elemAt fields 2) == null
    then [ ] else lib.splitString "," (lib.head fields)
  ) (lib.splitString "\n" (lib.concatLines cfg.jail.knownHosts));

  # The launcher drops withoutRelay while the relay is active; a host the relay declines keeps its rules.
  httpsFetchConfig = let
    hosts = lib.partition (host: lib.elem host knownHostNames && builtins.match "[A-Za-z0-9][A-Za-z0-9.-]*" host != null)
      (lib.attrNames cfg.jail.httpsFetch);
    rules = lib.concatMap (host: httpsFetchRules host cfg.jail.httpsFetch.${host});
  in { always = rules hosts.wrong; withoutRelay = rules hosts.right; };

  reservedPaths = lib.filter (path: path != "") (lib.splitString "\n" (builtins.readFile ../../tools/claude-tools/claude-jail/src/reserved-paths));
  overlaps = a: b: lib.hasPrefix "${a}/" "${b}/" || lib.hasPrefix "${b}/" "${a}/";
  isNormalized = path: !lib.any (c: c == "" || c == "." || c == "..") (lib.splitString "/" path);
in {
  imports = [
    ../net-options.nix
    (import ./agent-sweep.nix { inherit (p) agent-sweep; })
    (import ./gateway.nix { inherit (p) claude-gateway claude-gateway-stats claude-prices net-confine; })
    ./gh.nix
    (import ./github-mcp.nix { inherit (p) claude-github; })
    (import ./gitlab.nix { inherit (p) gitlab-mcp; })
    ./mem-sync.nix
    (import ./review.nix { inherit (p) claude-review-relay; })
  ];

  options.claude = {
    enable = lib.mkEnableOption "the jailed Claude Code setup";

    package = mkOption {
      type = types.package;
      default = import ../../pkgs/claude-code.nix { inherit pkgs inputs; };
      defaultText = lib.literalExpression "claude-code from claude-nix's nixpkgs-small input";
      description = "The Claude Code package the jail runs.";
    };

    internal.packages = mkOption {
      type = types.lazyAttrsOf types.package;
      default = p;
      internal = true;
      readOnly = true;
      description = "The claude-nix package set built for this configuration's claude.net and claude.package.";
    };

    internal.jailConfig = mkOption {
      inherit (json) type;
      default = jailConfig;
      internal = true;
      readOnly = true;
      description = "The configuration the launcher reads.";
    };

    projectsDir = mkOption {
      # Unquoted in systemd unit lines.
      type = types.addCheck (types.strMatching "/[^[:space:]\"'$`\\\\%:]*") (dir: !lib.hasSuffix "/" dir);
      default = "${config.home.homeDirectory}/Code";
      defaultText = lib.literalExpression ''"''${config.home.homeDirectory}/Code"'';
      description = "Directory holding the repositories, to which the IDE MCP filter and the agent-sweep timer are confined and from which, or from above which, no jail starts. A discovery task's meta orchestrator can read all of it. Give the real path: if it goes through a symlink, the agent-sweep timer does not recognise the repository of a running job or an open session.";
    };

    jail = {
      knownHosts = mkOption {
        type = types.listOf types.str;
        default = [ ];
        example = [ "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl" ];
        description = "known_hosts lines, the only SSH host keys the jail trusts, for git and for logins as another user such as `ssh root@host`. A host that is not listed, or is known only through a `@cert-authority` line, cannot be logged in to.";
      };
      sshAgentMode = mkOption {
        type = types.enum [ "confirm" "auto" "off" ];
        default = "confirm";
        description = ''
          `sshAgentMode` sets how the jail's SSH agent filter treats git signatures. `CLAUDE_SSH_AGENT` overrides it for one launch.

          - `confirm` asks before each git signature. You can instead allow 30 minutes of signatures for that key. In a child session of a cross-repository task (`claude-meta`) it counts as `auto`.
          - `auto` signs without asking.
          - `off` gives the jail no SSH agent, and also no git relay.

          This option does not govern logins. Every login asks, except for a push approved ahead (`/pre-approve`, `/away`). The approval of an away run also refuses every other login. Reads through the git relay do not ask, see `claude.jail.sshFetchMode`.
        '';
      };
      sshFetchMode = mkOption {
        type = types.enum [ "prompt" "relay" ];
        default = "relay";
        description = "How git fetches over SSH from the jail are authorized; `CLAUDE_SSH_FETCH` overrides it for one launch. `prompt` asks for every login, while `relay` lets the jail read, without a prompt, every repository your SSH agent's keys can read on a host that claude.jail.knownHosts lists by plain name or, for that port only, as `[host]:port`.";
      };
      sshAgentUnlock = mkOption {
        type = types.nullOr types.path;
        default = null;
        description = ''
          Program that unlocks the keys of the SSH agent, such as a password manager's opener, or null. It is started without arguments by the SSH agent filter when a jail lists the agent's keys and the agent holds none, so any jail can start it, by F7 in a tmux popup on the host and, with claude.jail.unlockPhraseFile set, by the host command broker while an approved `host-run` command waits for the vault. With null, an empty agent is left alone and F7 goes to the pane. The program must ask on the controlling terminal when it has one, as it does on F7. From the filter it has none.

          It gets a cleared environment with `HOME`, `USER`, `LANG`, `XDG_RUNTIME_DIR` and, where set, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME` and `GNUPGHOME`. On F7 it also gets `TERM`, and from the filter `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY` and `DBUS_SESSION_BUS_ADDRESS` where set. It gets no `PATH` and has to bring its own.

          `CLAUDE_UNLOCK_UNTIL=<epoch seconds>` means that a Claude session caused the call and there is no terminal: wait at most until then. The filter sets it to now plus claude.jail.promptTimeout. Approved `host-run` commands get it too, as the arrival of the request plus that timeout.

          To tell you to press F7 while it waits, a program runs `''${config.claude.internal.packages.claude-unlock-wait}/bin/claude-unlock-wait <epoch seconds> <check> [args…]`. It shows a notice on the terminals of the Claude sessions until `<check>` succeeds, then exits 0. It exits 1 at the deadline and 3 when no tmux server answers. Each check is cut off after 2 s, or at the deadline when that is sooner, but always gets at least a second, and one that succeeds wins over the deadline.

          With claude.jail.unlockPhraseFile set, the program must also take the password from stdin, which `CLAUDE_UNLOCK_STDIN=1` tells it. It is then started without arguments in `/`, in a new session without a controlling terminal, with inherited descriptors closed and with stdout and stderr on `/dev/null`. stdin carries the password until it ends: at most 1024 bytes, without a newline. An empty stdin means to load the keys if the vault is open, and not to ask. Besides `CLAUDE_UNLOCK_STDIN` it gets only the variables from `HOME` to `GNUPGHOME` above, so neither `DISPLAY` nor `CLAUDE_UNLOCK_UNTIL`. It must exit 0 when the vault is unlocked, 4 when the password was wrong or the vault is still locked, and with any other status on another failure. It may go on after its screen has closed, while Esc during the unlock sends SIGTERM to its process group.

          Approved `host-run` commands then also get `CLAUDE_UNLOCK_PIPE`, the path of a FIFO over which `claude-unlock-wait` tells the broker whether the vault is locked. A program that clears its environment must pass it on to `claude-unlock-wait`. With it, `claude-unlock-wait` shows no notice and never exits 3, and it exits 1 when the path is no FIFO and the vault is locked.
        '';
      };
      unlockPhraseFile = mkOption {
        type = types.nullOr types.str;
        default = null;
        example = "/home/alice/.config/claude-unlock-phrase";
        description = ''
          File with a personal phrase, or null. With a file, you type the vault's password on the approval screen of a session, and the program of claude.jail.sshAgentUnlock must read it from stdin. A jail can draw the same screen but does not know the phrase, so type the password only when the screen shows it.

          Without a regular file of yours that is no symlink and that group and others cannot access, there is no such screen.

          It is a string, since a path literal would copy the file to the store, which jails can read. The path must be below the home directory or `/run/`, and the launcher refuses to start a session or a job whose jail could read the file, such as one in its directory. End every session and job whose jail could read the file before you write it, since the launcher checks only when a session or a job starts. The check does not see a second path to the same file, such as the source of a bind mount like `/persist`.

          With null, claude.jail.sshAgentUnlock never gets a password on stdin.
        '';
      };
      hostExecMode = mkOption {
        type = types.enum [ "on" "off" ];
        default = "on";
        description = "Whether the jail gets the broker that host-run talks to; `CLAUDE_HOST_EXEC` overrides it for one launch. `on` lets the session run host commands and start jobs that you approve, `off` does not.";
      };
      promptMode = mkOption {
        type = types.enum [ "terminal" "dialog" ];
        default = "terminal";
        description = "Where host prompts show; `CLAUDE_PROMPT` overrides it for one launch. `terminal` shows them in a terminal attached to the session, waits for one when there is none and falls back to a zenity dialog only when tmux fails, `dialog` always uses a zenity dialog.";
      };
      promptTimeout = mkOption {
        type = types.ints.between 1 timeouts.max;
        inherit (timeouts) default;
        description = "Seconds the SSH agent filter and the host command broker wait for an answer to a host prompt before they deny the request, including the time the prompt waits for a terminal or for other prompts on the same one. The limit of ${toString timeouts.max} keeps the wait within the 600 s after which Claude Code's Bash tool stops a call.";
      };
      env = mkOption {
        type = types.attrsOf quotable;
        default = { };
        description = "Environment variables set in every jailed session and job.";
      };
      presets.anthropic.env = mkOption {
        type = types.attrsOf quotable;
        default = { };
        description = "Environment variables set in a jailed session launched with the anthropic preset, which an unset or empty `CLAUDE_PRESET` selects. They override `claude.jail.env` and `claude.jail.passEnv`.";
      };
      presets.hetzner.env = mkOption {
        type = types.attrsOf quotable;
        default = { };
        description = "Environment variables set in a jailed session launched with `CLAUDE_PRESET=hetzner`, which routes through the gateway and exists only when `claude.hetzner.keyFile` is set. They override `claude.jail.env` and `claude.jail.passEnv`.";
      };
      passEnv = mkOption {
        type = types.listOf (types.strMatching identifier);
        default = [ ];
        description = "Environment variables passed from the launching shell into the jail and the jobs it starts, empty when unset. A job gets none that names an agent, a socket, the gateway or a task, and an `LD_*` variable is always empty in it.";
      };
      httpsFetch = mkOption {
        type = types.attrsOf (types.either (types.listOf (types.strMatching hostOrOwner)) (types.submodule {
          options.except = mkOption {
            type = types.listOf (types.strMatching "${hostOrOwner}(/${hostOrOwner})?");
            default = [ ];
            description = "Owners (`owner`) and repositories (`owner/repo`) of the host that stay on SSH.";
          };
        }));
        default = { };
        example = {
          "github.com" = { except = [ "my-account" "acme/private-repo" ]; };
          "git.example.org" = [ "NixOS" "nix-community" ];
        };
        description = "Hosts whose repositories git in the jail fetches over HTTPS without an SSH login or host prompt, trusting the web PKI instead of claude.jail.knownHosts; while the git relay is on, a host that knownHosts lists by plain name stays on SSH and goes through the relay. Each value is a list of owners, or `{ except = [ ... ]; }` for everything on the host but the listed `owner` or `owner/repo` entries.";
      };
      sessionLoop = mkOption {
        type = types.nullOr types.path;
        default = null;
        description = "Program the jail runs claude through, with the real binary in CLAUDE_HANDOFF_CLAUDE, so a session can restart itself; null runs claude directly.";
      };
      extraBindPaths = mkOption {
        type = types.listOf (types.addCheck (types.strMatching "[A-Za-z0-9._/-]+") isNormalized);
        default = [ ];
        description = "Directories relative to the home directory that the jail can write, created when missing; the launcher refuses an entry that passes through a symlink, is not a directory, or overlaps the projects directory, `~/.local/state/claude-task`, `~/.local/state/claude-job` or a path the jail binds itself, such as `~/.cache`, `~/.claude` or `~/.config/git`. A job gets them too, except `~/.claude-mem`, and is refused when an entry overlaps the target of a symlink at `~/.claude-mem`, `~/.config/git`, `~/.config/git/config` or `~/.gitconfig`.";
      };
    };

    task.enable = lib.mkEnableOption "the claude-meta command for tasks that span several repositories";

    settings = mkOption {
      inherit (json) type;
      default = { };
      description = "Settings Nix owns in ~/.claude/settings.json; each top-level key replaces the file's on every activation.";
    };

    settingsDefaults = mkOption {
      inherit (json) type;
      default = { };
      description = "Contents of ~/.claude/settings.json when activation finds no such file.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [ {
      assertion = lib.all (name: builtins.match identifier name != null)
        (lib.concatMap lib.attrNames [ cfg.jail.env cfg.jail.presets.anthropic.env cfg.jail.presets.hetzner.env ]);
      message = "claude.jail.env and claude.jail.presets.<name>.env names must be shell identifiers.";
    } {
      assertion = lib.all (host: builtins.match hostOrOwner host != null) (lib.attrNames cfg.jail.httpsFetch);
      message = "claude.jail.httpsFetch host names may hold only letters, digits, `.`, `_` and `-`.";
    } {
      assertion = lib.all (value: lib.isList value || !lib.any (lib.hasSuffix ".git") value.except) (lib.attrValues cfg.jail.httpsFetch);
      message = "claude.jail.httpsFetch except entries must not end in `.git`.";
    } {
      assertion = !lib.any (path:
        lib.any (overlaps path) reservedPaths || overlaps "${config.home.homeDirectory}/${path}" cfg.projectsDir
      ) cfg.jail.extraBindPaths;
      message = "claude.jail.extraBindPaths must not hold the projects directory or any of ${lib.concatMapStringsSep ", " (path: "~/${path}") reservedPaths}, a directory above one of them or a path inside one: a jail must not be able to write them.";
    } {
      assertion = phraseFile == null || cfg.jail.sshAgentUnlock != null;
      message = "claude.jail.unlockPhraseFile needs claude.jail.sshAgentUnlock, whose program gets the password.";
    } {
      assertion = phraseFile == null
        || lib.any (dir: lib.hasPrefix dir phraseFile) [ "${config.home.homeDirectory}/" "/run/" ] && isNormalized (lib.removePrefix "/" phraseFile);
      message = "claude.jail.unlockPhraseFile must be an absolute path below the home directory or /run/, without empty, `.` or `..` components: jails can read files elsewhere, such as in the store.";
    } {
      assertion = phraseFile == null || !lib.any (overlaps phraseFile)
        ([ cfg.projectsDir ] ++ map (path: "${config.home.homeDirectory}/${path}") (reservedPaths ++ cfg.jail.extraBindPaths));
      message = "claude.jail.unlockPhraseFile must not lie in the projects directory, in a claude.jail.extraBindPaths entry or in any of ${lib.concatMapStringsSep ", " (path: "~/${path}") reservedPaths}: a jail must not be able to read it.";
    } ];

    home.packages = [ claudeAttach p.claude-paste-image ] ++ lib.optional cfg.task.enable claudeMeta;

    programs.claude-code = {
      enable = true;
      package = claudeJailed;
      mcpServers = lib.mapAttrs (_: { port, ... }: {
        type = "http";
        url = "http://127.0.0.1:${toString port}/stream";
      }) cfg.net.ideMcp;
    };

    # The jail reaches the IDE MCP servers only through these filtering proxies.
    systemd.user.services = lib.mapAttrs' (ide: { port, upstream }: lib.nameValuePair "claude-mcp-${ide}" {
      Unit.Description = "MCP filter for ${ide}";
      Service = {
        ExecStart = "${p.claude-tools}/bin/mcp-filter ${toString port} ${toString upstream} ${cfg.projectsDir}";
        Restart = "always";
        RestartSec = 5;
        ProtectSystem = "strict";
        ProtectHome = "read-only";
        PrivateTmp = true;
        NoNewPrivileges = true;
        RestrictAddressFamilies = "AF_INET AF_INET6 AF_UNIX";
        MemoryMax = "512M";
        SystemCallFilter = "@system-service";
        RestrictNamespaces = true;
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        PrivateDevices = true;
        UMask = "0077";
        # The sockets in the runtime directory, such as the user bus, would lead around the masks.
        # The state directory holds the GitHub proxy's socket; that one's own directory can be missing when the unit starts.
        InaccessiblePaths = [ "-%h/.ssh" "-%h/.gnupg" "-%h/.local/state" "-%t" ] ++ import ../../lib/secrets.nix;
      };
      Install.WantedBy = [ "default.target" ];
    }) cfg.net.ideMcp;

    # Sessions yield CPU and memory to the desktop instead of starving it.
    systemd.user.slices.claude.Slice = {
      CPUWeight = 20;
      MemoryHigh = "60%";
      MemoryMax = "75%";
      ManagedOOMMemoryPressure = "kill";
    };

    # The daemon and its workers re-exec without `--settings`, so the layer is merged
    # into the file, its keys deleted first so changes win; dropped keys stay behind.
    home.activation.claudeCodeSettings = lib.hm.dag.entryAfter [ "linkGeneration" ] ''
      target=${lib.escapeShellArg "${config.programs.claude-code.configDir}/settings.json"}
      run mkdir -p -- "$(dirname -- "$target")"
      run ${p.claude-config-install}/bin/claude-config-install merge "$target" ${defaults} ${layer}
    '';

    # The launcher binds CLAUDE.md read-only and refuses a symlink, so HM's store link gives way to a regular file.
    home.file = lib.mkIf (context != "") {
      "${config.programs.claude-code.configDir}/CLAUDE.md".enable = lib.mkForce false;
    };
    home.activation.claudeCodeContext = lib.mkIf (context != "") (lib.hm.dag.entryAfter [ "claudeCodeSettings" ] ''
      run ${p.claude-config-install}/bin/claude-config-install install ${contextFile} ${lib.escapeShellArg "${config.programs.claude-code.configDir}/CLAUDE.md"} 444
    '');
  };
}
