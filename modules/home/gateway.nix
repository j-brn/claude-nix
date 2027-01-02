# claude-gateway: a local CLIProxyAPI that a jailed session uses when launched with CLAUDE_GATEWAY=1,
# by default when claude.gateway.default is set, or with a preset that routes through it, such as hetzner.
{ claude-gateway, claude-gateway-stats, claude-prices, net-confine }:
{ config, lib, options, ... }:
let
  inherit (config.claude.hetzner) keyFile;
  inherit (config.claude.gateway) stats watch;
  state = "%h/.local/state/claude-gateway";
  timers = lib.optional watch.enable "claude-gateway-watch.timer" ++ lib.optional stats.enable "claude-gateway-stats.timer";

  # What the options that are off left behind, after `~/.local/state/claude-gateway-`.
  # Without a push the report goes too: it may hold other machines' sums until the next tick rewrites it.
  stale = lib.optionals (!watch.enable) [ "report/limits.txt" "report/limits.txt.tmp" "usage/limits.json" "usage/limits.json.tmp" ]
    ++ lib.optionals (stats.push == null) [ "report/stats.txt" "report/stats.new" "stats/rollup/peers" "stats/sync.json" "stats/sync.new" ];

  sandbox = {
    ProtectSystem = "strict";
    ProtectHome = "tmpfs";
    # Otherwise it could freeze and kill the user's other units, since strict leaves /sys writable.
    ProtectControlGroups = true;
    BindPaths = state;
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
    # A process of the same user could crash it and read the tokens from the core dump.
    LimitCORE = 0;
    # Other secrets and the sockets of the user's session are below /run; name resolution needs the one directory.
    TemporaryFileSystem = "/run:ro";
  };

  # Core dumps and journal hold tokens, terminals take input, the Nix daemon gives a trusted user root, and a token
  # file may lie outside /run. The statistics unit needs the push token, so only the gateway and watch units hide it.
  hiddenFromAll = [ "-/dev/pts" "-/nix/var/nix/daemon-socket" "-/var/lib/systemd/coredump" "-/var/log/journal" ]
    ++ lib.optional config.claude.review.enable "-${config.claude.review.tokenFile}"
    ++ lib.optional config.claude.gh.enable "-${config.claude.gh.tokenFile}"
    ++ lib.optional config.claude.githubMcp.enable "-${config.claude.githubMcp.tokenFile}";
  hiddenFromGatewayAndWatch = hiddenFromAll ++ lib.optional (stats.push != null) "-${stats.push.tokenFile}";

  # The front of an ExecStart that leaves the program only these TCP ports.
  confine = { connect ? [ ], bind ? [ ] }: lib.concatStringsSep " "
    ([ (lib.getExe net-confine) ] ++ map (port: "--connect ${port}") (lib.unique connect) ++ map (port: "--bind ${port}") bind ++ [ "-- " ]);
  portOf = url: let port = builtins.match "https://[^/]*:([0-9]+)(/.*)?" url; in if port == null then "443" else lib.head port;

  # Such a unit runs only while the gateway does.
  boundToGateway = {
    BindsTo = "claude-gateway.service";
    After = "claude-gateway.service";
  };

  # The gateway starts it.
  timerFor = what: {
    Unit = boundToGateway // { Description = "Regular ${what}"; };
    Timer = {
      OnActiveSec = "10s";
      OnUnitInactiveSec = "5min";
    };
  };
in
{
  options.claude.gateway.default = lib.mkOption {
    type = lib.types.bool;
    default = false;
    description = "Whether a session with the anthropic preset goes through the gateway when `CLAUDE_GATEWAY` is unset or empty, which needs a Claude account signed in with `claude-gateway login`. `CLAUDE_GATEWAY=0` uses the org login for one launch, `CLAUDE_GATEWAY=1` the gateway.";
  };

  options.claude.gateway.stats.enable = lib.mkEnableOption "" // {
    description = "Whether the gateway records the token use of each request in `~/.local/state/claude-gateway-usage`: time, account, provider, model, token counts, session id and whether it succeeded, but nothing of what was sent or answered. `accounts.json` there holds the email and organization of each account. Every 5 minutes while the gateway runs, the records are summed by day, for `claude-gateway stats` and for a report that every jailed session can read. It names the accounts by email, with the organization where two share one, and holds model and project names, token sums and estimated costs, with `claude.gateway.stats.push` also those of the other machines. The report also names the meta tasks of this machine with their sums.";
  };

  options.claude.gateway.stats.push = lib.mkOption {
    type = lib.types.nullOr (lib.types.submodule {
      options = {
        url = lib.mkOption {
          inherit (options.claude.memSync.hubUrl) type;
          description = "URL of the usage service, without a path or a trailing slash.";
          example = "https://usage.example.com";
        };
        tokenFile = lib.mkOption {
          inherit (options.claude.memSync.tokenFile) type;
          description = "Runtime path of a file holding this machine's token for the usage service; a path the jail can read exposes the token to sessions. Without the file nothing is sent, and the statistics say so.";
          example = "/run/agenix/claude-usage-token";
        };
      };
    });
    default = null;
    description = "Usage service, as `services.claude-usage-hub` runs it, that gets this machine's daily sums, the sums and the name of each of its meta tasks and, with `claude.gateway.watch.enable`, the limits of its accounts, and gives it the sums of the other machines. When null, nothing leaves this machine.";
  };

  options.claude.gateway.watch.enable = lib.mkEnableOption "" // {
    description = "Whether to read the limits of the signed-in Claude accounts every 5 minutes while the gateway runs. Once every account is at 90 % or more of a limit and a usage reset helps, a notice shows on the terminals of the sessions, and F6 there opens a choice of the resets on the host. This polls an undocumented endpoint, and every jailed session can read the account emails, organization names and limits.";
  };

  options.claude.hetzner.keyFile = lib.mkOption {
    type = lib.types.nullOr (lib.types.strMatching "/[^ %:\"]+");
    default = null;
    description = "Runtime path of a file holding the Hetzner Inference API token, such as a sops-nix or agenix secret owned by the user; a path the jail can read exposes the token to sessions. When null, the gateway has no Hetzner upstream and there is no hetzner preset.";
    example = "/run/secrets/hetzner/inference-token";
  };

  config = lib.mkIf config.claude.enable {
    assertions = [{
      assertion = stats.push != null -> stats.enable;
      message = "claude.gateway.stats.push needs claude.gateway.stats.enable.";
    }];

    home.packages = [ claude-gateway ];

    # Started on demand by the jail wrapper, never at login.
    systemd.user.services.claude-gateway = {
      Unit = {
        Description = "Claude gateway (CLIProxyAPI on loopback)";
        ConditionPathExists = "%h/.local/state/claude-gateway/api-key";
        StartLimitIntervalSec = 60;
        StartLimitBurst = 3;
        Wants = lib.mkIf (timers != [ ]) timers;
      };
      Service = sandbox // {
        ExecStart = confine {
          connect = [ "443" "53" (portOf (import ../../lib/hetzner.nix).baseUrl) ];
          bind = [ (toString config.claude.net.gatewayPort) ];
        } + "${claude-gateway}/bin/claude-gateway start";
        Restart = "on-failure";
        RestartSec = 5;
        # Optional, so a missing secret leaves the claude.ai upstream running.
        BindReadOnlyPaths = [ "-/run/systemd/resolve" ] ++ lib.optional (keyFile != null) "-${keyFile}";
        Environment = lib.optional (keyFile != null) "CLAUDE_GATEWAY_HETZNER_KEY_FILE=${keyFile}"
          ++ lib.optional stats.enable "CLAUDE_GATEWAY_STATS=1"
          ++ lib.optional watch.enable "CLAUDE_GATEWAY_WATCH=1";
        StateDirectory = lib.mkIf (timers != [ ]) "claude-gateway-usage";
        StateDirectoryMode = lib.mkIf (timers != [ ]) "0700";
        InaccessiblePaths = hiddenFromGatewayAndWatch;
      };
    };

    systemd.user.services.claude-gateway-watch = lib.mkIf watch.enable {
      Unit = boundToGateway // { Description = "Limits of the Claude gateway's accounts"; };
      Service = sandbox // {
        Type = "oneshot";
        ExecStart = confine { connect = [ "443" "53" ]; } + "${claude-gateway}/bin/claude-gateway watch";
        # The end of the gateway during a look is no failure, which systemd would see in a oneshot.
        SuccessExitStatus = "SIGTERM";
        StateDirectory = "claude-gateway-usage claude-gateway-report claude-gateway-limits";
        StateDirectoryMode = "0700";
        BindReadOnlyPaths = [ "-%t/claude-tmux" "-%t/claude-task" "-/run/systemd/resolve" ];
        InaccessiblePaths = hiddenFromGatewayAndWatch;
      };
    };

    systemd.user.timers.claude-gateway-watch = lib.mkIf watch.enable (timerFor "look at the limits of the Claude gateway's accounts");

    systemd.user.services.claude-gateway-stats = lib.mkIf stats.enable {
      Unit = boundToGateway // { Description = "Token statistics of the Claude gateway"; };
      # Without the gateway's state, which holds the account tokens. The gateway cannot replace any source of a bind here,
      # but a jailed session can replace those below ~/.claude by a symlink, so the program must take only names from there.
      Service = removeAttrs sandbox [ "BindPaths" ] // {
        Type = "oneshot";
        ExecStart = confine { connect = lib.optionals (stats.push != null) [ (portOf stats.push.url) "53" ]; }
          + "${claude-gateway-stats}/bin/claude-gateway-stats tick --usage ${state}-usage --state ${state}-stats"
          + " --projects %h/.claude/projects --task-sessions %h/.claude/task-sessions --tasks %h/.local/state/claude-task"
          + " --prices ${claude-prices} --report ${state}-report"
          + lib.optionalString (stats.push != null) " --url ${stats.push.url} --token-file ${stats.push.tokenFile}";
        # The sync ends by itself after 120 s; the rest is for the sums.
        TimeoutStartSec = "5min";
        SuccessExitStatus = "SIGTERM";
        StateDirectory = "claude-gateway-usage claude-gateway-stats claude-gateway-report";
        StateDirectoryMode = "0700";
        # The directory of the tasks holds their launchers' sockets, and a read-only bind does not stop a connect.
        RestrictAddressFamilies = "AF_INET AF_INET6";
        BindReadOnlyPaths = [ "-%h/.claude/projects" "-%h/.claude/task-sessions" "-%h/.local/state/claude-task" "-/run/systemd/resolve" ] ++ lib.optional (stats.push != null) "-${stats.push.tokenFile}";
        InaccessiblePaths = hiddenFromAll ++ lib.optional (keyFile != null) "-${keyFile}";
      };
    };

    systemd.user.timers.claude-gateway-stats = lib.mkIf stats.enable (timerFor "sum of the Claude gateway's token use");

    # Jails see the whole report directory when either option is on. The step runs once the units are stopped.
    home.activation.claudeGatewayReport = lib.mkIf (stale != [ ]) (lib.hm.dag.entryAfter [ "reloadSystemd" ] ''
      run rm -rf -- ${lib.escapeShellArgs (map (file: "${config.home.homeDirectory}/.local/state/claude-gateway-${file}") stale)} ||
        warnEcho "Old reports of claude-gateway were not removed, and jailed sessions may still read them."
    '');
  };
}
