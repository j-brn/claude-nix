# claude-gateway: a local CLIProxyAPI that a jailed session uses when launched with CLAUDE_GATEWAY=1,
# by default when claude.gateway.default is set, or with a preset that routes through it, such as hetzner.
{ claude-gateway }:
{ config, lib, ... }:
let
  inherit (config.claude.hetzner) keyFile;
  inherit (config.claude.gateway) stats;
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
      };
      Service = {
        ExecStart = "${claude-gateway}/bin/claude-gateway start";
        Restart = "on-failure";
        RestartSec = 5;
        ProtectSystem = "strict";
        ProtectHome = "tmpfs";
        BindPaths = "%h/.local/state/claude-gateway";
        # Optional, so a missing secret leaves the claude.ai upstream running.
        BindReadOnlyPaths = lib.mkIf (keyFile != null) "-${keyFile}";
        Environment = lib.optional (keyFile != null) "CLAUDE_GATEWAY_HETZNER_KEY_FILE=${keyFile}"
          ++ lib.optional stats.enable "CLAUDE_GATEWAY_STATS=1";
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
    };
  };
}
