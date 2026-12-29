# gitlab-mcp: a read-only GitLab MCP server on host loopback that jailed sessions reach through a forwarded port.
{ gitlab-mcp }:
{ config, lib, ... }:
let
  cfg = config.claude.gitlab;
  port = config.claude.net.gitlabPort;
in
{
  options.claude.gitlab = {
    enable = lib.mkEnableOption "the read-only GitLab MCP server for jailed sessions";
    apiUrl = lib.mkOption {
      type = lib.types.strMatching "https://[A-Za-z0-9._:/-]+";
      description = "Base URL of the GitLab instance.";
      example = "https://gitlab.example.com";
    };
    tokenFile = lib.mkOption {
      type = lib.types.strMatching "/[^ %:\"]+";
      description = "Runtime path of a file holding a GitLab token, all of whose read access every jail gets; a path the jail can read also exposes the token itself. Use a token with only the `read_api` scope.";
      example = "/run/agenix/gitlab-token";
    };
  };

  config = lib.mkIf (config.claude.enable && cfg.enable) {
    systemd.user.services.claude-gitlab-mcp = {
      Unit = {
        Description = "GitLab MCP server (read-only, on loopback)";
        ConditionPathExists = cfg.tokenFile;
      };
      Service = {
        # No arguments: upstream prefers a flag over the environment, so one would bypass the wrapper's policy.
        ExecStart = lib.getExe gitlab-mcp;
        Restart = "always";
        RestartSec = 5;
        LoadCredential = "token:${cfg.tokenFile}";
        Environment = [
          "PORT=${toString port}"
          "GITLAB_API_URL=${cfg.apiUrl}"
          "GITLAB_PERSONAL_ACCESS_TOKEN_FILE=%d/token"
          "STREAMABLE_HTTP_AUTH_TOKEN=claude-jail"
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

    # The bearer is not a secret: upstream refuses to start without one, and the nft rule in the NixOS module limits access.
    programs.claude-code.mcpServers.gitlab = {
      type = "http";
      url = "http://127.0.0.1:${toString port}/mcp";
      headers.Authorization = "Bearer claude-jail";
    };
  };
}
