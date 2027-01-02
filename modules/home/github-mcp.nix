# claude-github: GitHub's MCP server, read-only, and a proxy that passes a few GitHub requests, both behind a filter on the host.
# A jail that reached one of the two sockets would bypass the filter and its prompts.
{ claude-github }:
{ config, lib, pkgs, ... }:
let
  cfg = config.claude.githubMcp;
  githubToken = import ../../lib/github-token.nix { inherit lib pkgs; };
  option = "claude.githubMcp.tokenFile";
  readTools = lib.replaceStrings [ "\n" ] [ "," ] (lib.trim (builtins.readFile ../../tools/claude-tools/github-mcp-filter/src/read-tools));
  # The server takes the token from the environment only.
  server = pkgs.writeShellApplication {
    name = "claude-github-server";
    text = ''
      GITHUB_PERSONAL_ACCESS_TOKEN=$(<"$CREDENTIALS_DIRECTORY/token")
      export GITHUB_PERSONAL_ACCESS_TOKEN
      exec ${lib.getExe pkgs.github-mcp-server} "$@"
    '';
  };
in
{
  options.claude.githubMcp = {
    enable = lib.mkEnableOption "" // {
      description = "Whether jailed sessions get GitHub's API as MCP tools. A session can read whatever the token of `claude.githubMcp.tokenFile` can read; merges and workflow runs need a host prompt each. It cannot be combined with `claude.gh`.";
    };
    tokenFile = lib.mkOption {
      type = lib.types.strMatching "/[^ %:\"]+";
      description = "Runtime path of a file holding a fine-grained GitHub token, readable by the user; a path the jail can read exposes the token itself. The services read it when they start, and do not start without the file or with a token of another kind. Limit the token to selected repositories, with the permissions Metadata, Commit statuses, Issues and Pull requests to read, and Actions and Contents to read and write. The token could write on its own, but what a session writes with it needs the host prompt.";
      example = "/run/agenix/github-mcp-token";
    };
  };

  config = lib.mkIf (config.claude.enable && cfg.enable) {
    assertions = [ {
      assertion = !config.claude.gh.enable;
      message = "claude.githubMcp.enable and claude.gh.enable exclude each other, since gh writes to GitHub without the host prompt.";
    } ];

    systemd.user.sockets.claude-github-server = {
      Unit.Description = "GitHub MCP server for the filter of jailed sessions";
      Socket = {
        ListenStream = "%t/claude-github-server.sock";
        SocketMode = "0600";
        Accept = true;
        # Each session opens one connection at its start.
        MaxConnections = 32;
      };
      Install.WantedBy = [ "sockets.target" ];
    };

    systemd.user.services."claude-github-server@" = lib.recursiveUpdate
      (githubToken.serviceWithToken { name = "claude-github-server"; inherit option; inherit (cfg) tokenFile; program = "server"; })
      {
        Unit = {
          Description = "GitHub MCP server (read-only, for one session)";
          # Otherwise each session whose connection failed leaves a failed unit behind.
          CollectMode = "inactive-or-failed";
          # A new start would have no connection.
          X-SwitchMethod = "keep-old";
        };
        Service = {
          # GITHUB_TOOLSETS in the user's environment would add tools, and GITHUB_HOST would send the token to another host.
          ExecStart = "${lib.getExe' pkgs.coreutils "env"} -i CREDENTIALS_DIRECTORY=%d ${lib.getExe server} stdio --read-only --tools ${readTools}";
          # The abstract sockets of the user's session have no path that could be hidden.
          RestrictAddressFamilies = "AF_INET AF_INET6";
          # With 0 the kernel still starts systemd-coredump, which logs the environment and so the token; with 1 it does not.
          LimitCORE = 1;
          StandardInput = "socket";
          StandardOutput = "socket";
          StandardError = "journal";
        };
      };

    systemd.user.services.claude-github-proxy = githubToken.proxy {
      name = "claude-github";
      inherit option;
      inherit (cfg) tokenFile;
      description = "GitHub proxy for the filter of jailed sessions (on a socket)";
      caddyfile = ./github-mcp.Caddyfile;
    };

    # Claude Code starts it with the session's environment, in which the launcher names the filter's socket.
    programs.claude-code.mcpServers.github = {
      type = "stdio";
      command = "${claude-github}/bin/claude-github";
    };
  };
}
