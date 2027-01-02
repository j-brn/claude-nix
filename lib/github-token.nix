# The units that hold a GitHub token: the check of the token, their sandbox and the proxies that add it to requests.
{ lib, pkgs }:
let
  # A service that gets the token as the credential `token`, and starts only with one fine-grained token.
  serviceWithToken = { name, option, tokenFile, program }:
    let
      # Caddy strips one newline from the end of the file.
      checkToken = pkgs.writeShellApplication {
        name = "${name}-check-token";
        text = ''
          IFS= read -r -d "" token <"$CREDENTIALS_DIRECTORY/token" || true

          if [[ ! ''${token%$'\n'} =~ ^github_pat_[A-Za-z0-9_]+$ ]]; then
            echo "The file of ${option} does not hold exactly one fine-grained token (github_pat_...), so the ${program} does not start." >&2
            exit 1
          fi
        '';
      };
    in
    {
      Unit.ConditionPathExists = tokenFile;
      Service = {
        # A condition, since Restart would repeat a failed ExecStartPre.
        ExecCondition = lib.getExe checkToken;
        LoadCredential = "token:${tokenFile}";
        ProtectSystem = "strict";
        ProtectHome = "tmpfs";
        # Otherwise it could freeze and kill the user's other units, since strict leaves /sys writable.
        ProtectControlGroups = true;
        # AF_UNIX would open the user bus below /run and the Nix daemon, which lead around the sandbox.
        TemporaryFileSystem = "/run:ro";
        BindReadOnlyPaths = "-/run/systemd/resolve";
        InaccessiblePaths = lib.concatStringsSep " " (import ./secrets.nix ++ [ "-/dev/pts" "-/nix/var/nix/daemon-socket" ]);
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
    };
in
{
  inherit serviceWithToken;

  # A Caddy whose Caddyfile binds a socket in the state directory `name`.
  proxy = { name, option, tokenFile, description, caddyfile }:
    lib.recursiveUpdate (serviceWithToken { inherit name option tokenFile; program = "proxy"; }) {
      Unit.Description = description;
      Service = {
        ExecStart = "${lib.getExe pkgs.caddy} run --adapter caddyfile --config ${caddyfile}";
        Restart = "always";
        RestartSec = 5;
        StateDirectory = name;
        StateDirectoryMode = "0700";
        # Caddy logs an error at every start when it cannot write its data directory.
        Environment = [ "XDG_DATA_HOME=/tmp" ];
      };
      Install.WantedBy = [ "default.target" ];
    };
}
