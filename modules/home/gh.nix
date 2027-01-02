# claude-gh: a proxy on a host socket that adds a GitHub token to the requests of gh in jailed sessions.
{ config, lib, pkgs, ... }:
let
  cfg = config.claude.gh;
  githubToken = import ../../lib/github-token.nix { inherit lib pkgs; };
in
{
  options.claude.gh = {
    enable = lib.mkEnableOption "" // {
      description = "Whether jailed sessions get the GitHub CLI `gh`. Its requests go through a proxy on the host that adds the token of `claude.gh.tokenFile`, so every session can use all of the token's permissions without a prompt, but cannot read the token.";
    };
    tokenFile = lib.mkOption {
      type = lib.types.strMatching "/[^ %:\"]+";
      description = "Runtime path of a file holding a fine-grained GitHub token, readable by the user; a path the jail can read exposes the token itself. The service reads it when it starts, and does not start without the file or with a token of another kind. Leave out the permission to write contents, since such a token could change branches without the host prompt for a push.";
      example = "/run/agenix/github-token";
    };
  };

  config = lib.mkIf (config.claude.enable && cfg.enable) {
    systemd.user.services.claude-gh = githubToken.proxy {
      name = "claude-gh";
      option = "claude.gh.tokenFile";
      inherit (cfg) tokenFile;
      description = "GitHub proxy for gh in jailed sessions (on a socket)";
      caddyfile = ./gh.Caddyfile;
    };
  };
}
