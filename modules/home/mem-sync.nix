# claude-mem-sync: a proxy on host loopback that adds the hub token to the sync requests of jailed claude-mem workers.
{ config, lib, pkgs, ... }:
let
  cfg = config.claude.memSync;
  deviceId = pkgs.callPackage ../../pkgs/claude-mem-device-id.nix { };
in
{
  options.claude.memSync = {
    enable = lib.mkEnableOption "syncing claude-mem's observations and summaries with a self-hosted hub";
    hubUrl = lib.mkOption {
      type = lib.types.strMatching "https://[A-Za-z0-9][A-Za-z0-9.-]*(:[0-9]+)?";
      description = "URL of the sync hub, without a path or a trailing slash.";
      example = "https://memory.example.com";
    };
    tokenFile = lib.mkOption {
      type = lib.types.strMatching "/[^ %:\"]+";
      description = "Runtime path of a file holding this machine's hub token, which the proxy adds to the requests of every jail; a path the jail can read exposes the token itself.";
      example = "/run/agenix/claude-mem-sync-token";
    };
    excludeProjects = lib.mkOption {
      type = lib.types.listOf (lib.types.strMatching ".*[^/]");
      default = [ ];
      description = "Projects whose observations and summaries are not uploaded. A name also covers the git worktrees of the project, that is every project whose name starts with `<name>/`. When a project is added here, a batch already prepared for upload, at most 40 entries, still goes out, sessions already running keep the old list, and entries uploaded earlier stay on the hub. Session titles and project renames of an excluded project are still uploaded, and they can carry the project's name or a title.";
      example = [ "private-notes" ];
    };
  };

  config = lib.mkIf (config.claude.enable && cfg.enable) {
    systemd.user.services.claude-mem-sync = {
      Unit = {
        Description = "claude-mem sync proxy (on loopback)";
        ConditionPathExists = cfg.tokenFile;
      };
      Service = {
        ExecStart = "${lib.getExe pkgs.caddy} run --adapter caddyfile --config ${./mem-sync.Caddyfile}";
        Restart = "always";
        RestartSec = 5;
        LoadCredential = "token:${cfg.tokenFile}";
        Environment = [
          "CLAUDE_MEM_SYNC_PORT=${toString config.claude.net.memSyncPort}"
          "CLAUDE_MEM_SYNC_HUB_URL=${cfg.hubUrl}"
          # Caddy logs an error at every start when it cannot write its data directory.
          "XDG_DATA_HOME=/tmp"
        ];
        ProtectSystem = "strict";
        ProtectHome = "tmpfs";
        InaccessiblePaths = lib.concatStringsSep " " (import ../../lib/secrets.nix);
        PrivateTmp = true;
        NoNewPrivileges = true;
        RestrictAddressFamilies = "AF_INET AF_INET6";
        MemoryMax = "512M";
        SystemCallFilter = "@system-service";
        RestrictNamespaces = true;
        LockPersonality = true;
        PrivateDevices = true;
        UMask = "0077";
        # A process of the same user, such as the gateway, could crash it and read the token from the core dump.
        LimitCORE = 0;
      };
      Install.WantedBy = [ "default.target" ];
    };

    # The jail can write the data directory, so what it plants there must not stop the rest of the activation.
    home.activation.claudeMemDeviceId = lib.hm.dag.entryAfter [ "linkGeneration" ] ''
      run ${lib.getExe deviceId} ${lib.escapeShellArg "${config.home.homeDirectory}/.claude-mem"} ||
        warnEcho "claude-mem has no valid device id for the sync; repair ~/.claude-mem/settings.json and run the activation again as https://j-brn.github.io/claude-nix/memory-sync.html#device-id describes."
    '';
  };
}
