# claude-gh: a proxy on a host socket that adds a GitHub token to the requests of gh in jailed sessions.
{ config, lib, pkgs, ... }:
let
  cfg = config.claude.gh;
  # Caddy strips one newline from the end of the file.
  checkToken = pkgs.writeShellApplication {
    name = "claude-gh-check-token";
    text = ''
      IFS= read -r -d "" token <"$CREDENTIALS_DIRECTORY/token" || true

      if [[ ! ''${token%$'\n'} =~ ^github_pat_[A-Za-z0-9_]+$ ]]; then
        echo "The file of claude.gh.tokenFile does not hold exactly one fine-grained token (github_pat_...), so the proxy does not start." >&2
        exit 1
      fi
    '';
  };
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
    systemd.user.services.claude-gh = {
      Unit = {
        Description = "GitHub proxy for gh in jailed sessions (on a socket)";
        ConditionPathExists = cfg.tokenFile;
      };
      Service = {
        # A condition, since Restart would repeat a failed ExecStartPre.
        ExecCondition = lib.getExe checkToken;
        ExecStart = "${lib.getExe pkgs.caddy} run --adapter caddyfile --config ${./gh.Caddyfile}";
        Restart = "always";
        RestartSec = 5;
        LoadCredential = "token:${cfg.tokenFile}";
        StateDirectory = "claude-gh";
        StateDirectoryMode = "0700";
        # Caddy logs an error at every start when it cannot write its data directory.
        Environment = [ "XDG_DATA_HOME=/tmp" ];
        ProtectSystem = "strict";
        ProtectHome = "tmpfs";
        # Otherwise it could freeze and kill the user's other units, since strict leaves /sys writable.
        ProtectControlGroups = true;
        # AF_UNIX would open the user bus below /run and the Nix daemon, which lead around the sandbox.
        TemporaryFileSystem = "/run:ro";
        BindReadOnlyPaths = "-/run/systemd/resolve";
        InaccessiblePaths = lib.concatStringsSep " " (import ../../lib/secrets.nix ++ [ "-/dev/pts" "-/nix/var/nix/daemon-socket" ]);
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
        # A process of the same user, such as the gateway, could crash it and read the token from the core dump.
        LimitCORE = 0;
      };
      Install.WantedBy = [ "default.target" ];
    };
  };
}
