# claude-gateway: a local CLIProxyAPI that a jailed session uses when launched with CLAUDE_GATEWAY=1,
# by default when claude.gateway.default is set, or with a preset that routes through it, such as hetzner.
{ claude-gateway }:
{ config, lib, ... }:
let
  inherit (config.claude.hetzner) keyFile;
  inherit (config.claude.gateway) stats watch;

  sandbox = {
    ProtectSystem = "strict";
    ProtectHome = "tmpfs";
    BindPaths = "%h/.local/state/claude-gateway";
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
  };

  # Such a unit runs only while the gateway does.
  boundToGateway = {
    BindsTo = "claude-gateway.service";
    After = "claude-gateway.service";
  };
in
{
  options.claude.gateway.default = lib.mkOption {
    type = lib.types.bool;
    default = false;
    description = "Whether a session with the anthropic preset goes through the gateway when `CLAUDE_GATEWAY` is unset or empty, which needs a Claude account signed in with `claude-gateway login`. `CLAUDE_GATEWAY=0` uses the org login for one launch, `CLAUDE_GATEWAY=1` the gateway.";
  };

  options.claude.gateway.stats.enable = lib.mkEnableOption "" // {
    description = "Whether the gateway records the token use of each request in `~/.local/state/claude-gateway/usage`: time, account, provider, model, token counts, session id and whether it succeeded, but nothing of what was sent or answered. `accounts.json` there holds the email and organization of each account.";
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
    home.packages = [ claude-gateway ];

    # Started on demand by the jail wrapper, never at login.
    systemd.user.services.claude-gateway = {
      Unit = {
        Description = "Claude gateway (CLIProxyAPI on loopback)";
        ConditionPathExists = "%h/.local/state/claude-gateway/api-key";
        StartLimitIntervalSec = 60;
        StartLimitBurst = 3;
        Wants = lib.mkIf watch.enable "claude-gateway-watch.timer";
      };
      Service = sandbox // {
        ExecStart = "${claude-gateway}/bin/claude-gateway start";
        Restart = "on-failure";
        RestartSec = 5;
        # Optional, so a missing secret leaves the claude.ai upstream running.
        BindReadOnlyPaths = lib.mkIf (keyFile != null) "-${keyFile}";
        Environment = lib.optional (keyFile != null) "CLAUDE_GATEWAY_HETZNER_KEY_FILE=${keyFile}"
          ++ lib.optional stats.enable "CLAUDE_GATEWAY_STATS=1"
          ++ lib.optional watch.enable "CLAUDE_GATEWAY_WATCH=1";
      };
    };

    systemd.user.services.claude-gateway-watch = lib.mkIf watch.enable {
      Unit = boundToGateway // { Description = "Limits of the Claude gateway's accounts"; };
      Service = sandbox // {
        Type = "oneshot";
        ExecStart = "${claude-gateway}/bin/claude-gateway watch";
        # The end of the gateway during a look is no failure, which systemd would see in a oneshot.
        SuccessExitStatus = "SIGTERM";
        BindReadOnlyPaths = [ "-%t/claude-tmux" "-%t/claude-task" ];
      };
    };

    # The gateway starts it.
    systemd.user.timers.claude-gateway-watch = lib.mkIf watch.enable {
      Unit = boundToGateway // { Description = "Regular look at the limits of the Claude gateway's accounts"; };
      Timer = {
        OnActiveSec = "10s";
        OnUnitInactiveSec = "5min";
      };
    };

    # The statistics keep the directory bound into jails. The step runs once the units of the watch are stopped, and a
    # symlink, which the gateway could leave there, is not bound and not followed.
    home.activation.claudeGatewayReport = lib.mkIf (!watch.enable) (lib.hm.dag.entryAfter [ "reloadSystemd" ] ''
      report=${lib.escapeShellArg "${config.home.homeDirectory}/.local/state/claude-gateway/report"}
      [[ -L $report ]] || run rm -f -- "$report/limits.txt" "$report/limits.txt.tmp" ||
        warnEcho "The old $report/limits.txt was not removed, and jailed sessions may still read it."
    '');
  };
}
