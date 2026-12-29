# claude-review-tunnel: takes registrations of review containers on host loopback and connects them to the review relay.
{ claude-review-relay }:
{ config, lib, ... }:
let
  cfg = config.claude.review;
  net = import ../../lib/net.nix config.claude.net;
  httpsUrl = lib.types.strMatching "https://[a-z0-9]([a-z0-9.-]*[a-z0-9])?";
in
{
  options.claude.review = {
    enable = lib.mkEnableOption "" // {
      description = "Whether the pages of human and design reviews are reached through a relay, as `services.claude-review-relay` runs it, instead of on this machine only. The review itself stays in its container here. The helper prints the local URL when the relay does not answer as the review starts, when the session was launched with `CLAUDE_REVIEW=local`, or when `claude.review.localOnly` covers its directory. The relay's host can read every page it passes on and can forge a verdict.";
    };
    url = lib.mkOption {
      type = httpsUrl;
      description = "URL of the relay's `publicHost`, without a port, a path or a trailing slash.";
      example = "https://review.example.com";
    };
    frameUrl = lib.mkOption {
      type = httpsUrl;
      description = "URL of the relay's `frameHost`, without a port, a path or a trailing slash.";
      example = "https://review-frame.example.com";
    };
    tokenFile = lib.mkOption {
      type = lib.types.strMatching "/[^ %:\"]+";
      description = "Runtime path of a file holding this machine's token for the relay, readable by the user; a path the jail can read exposes the token itself. The service reads it when it starts, and does not start without the file.";
      example = "/run/agenix/claude-review-token";
    };
    localOnly = lib.mkOption {
      type = lib.types.listOf (lib.types.addCheck (lib.types.strMatching "(/[^/\n]+)+") (dir: !lib.any (part: part == "." || part == "..") (lib.splitString "/" dir)));
      default = [ ];
      description = "Absolute paths of directories, without a trailing slash and without `.` or `..` in them, whose reviews never go through the relay. An entry names the root of a repository or a directory above it, and also covers the git worktrees of a repository there. An entry inside a repository has no effect. Name the real path, without symlinks, because the jail cannot resolve a symlink outside the project. This guards against accidents, not against a hostile session, which can register its own container.";
      example = [ "/home/alice/Code/private" ];
    };
  };

  config = lib.mkIf (config.claude.enable && cfg.enable) {
    claude.jail.passEnv = [ "CLAUDE_REVIEW" ];

    systemd.user.services.claude-review-tunnel = {
      Unit = {
        Description = "Tunnel of review pages to the review relay";
        ConditionPathExists = cfg.tokenFile;
      };
      Service = {
        ExecStart = "${lib.getExe claude-review-relay} connect --listen 127.0.0.1:${toString net.reviewPort} --relay ${cfg.url}"
          + " --token-file %d/token --ports ${net.dockerTcp} --state-file %S/claude-review-tunnel/reviews.json";
        Restart = "always";
        RestartSec = 5;
        LoadCredential = "token:${cfg.tokenFile}";
        StateDirectory = "claude-review-tunnel";
        StateDirectoryMode = "0700";
        ProtectSystem = "strict";
        ProtectHome = "tmpfs";
        InaccessiblePaths = lib.concatStringsSep " " (import ../../lib/secrets.nix);
        PrivateTmp = true;
        NoNewPrivileges = true;
        RestrictAddressFamilies = "AF_INET AF_INET6";
        # A relayed request holds two sockets, and 16 reviews with 32 connections each exceed the default of 1024.
        LimitNOFILE = 8192;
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
  };
}
