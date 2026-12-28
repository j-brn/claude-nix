{ config, lib, utils, ... }:
let
  inherit (lib) mkOption types;
  cfg = config.services.claude-usage-hub;

  socket = address: port: "${if lib.hasInfix ":" address then "[${address}]" else address}:${toString port}";
in {
  options.services.claude-usage-hub = {
    enable = lib.mkEnableOption "the service that stores the daily token totals of several machines";

    package = mkOption {
      type = types.package;
      description = "Package whose main program is `claude-usage-hub`. The flake's `nixosModules.usage-hub` sets it to the flake's own package.";
    };

    listenAddress = mkOption {
      type = types.str;
      default = "127.0.0.1";
      description = "IP address of the API that the machines reach with their tokens. Write an IPv6 address without brackets.";
    };

    port = mkOption {
      type = types.port;
      description = "Port of the API.";
    };

    metricsAddress = mkOption {
      type = types.str;
      default = "127.0.0.1";
      description = ''
        IP address of the Prometheus metrics, which need no token and show account emails and project
        names, so only Prometheus should be able to reach it. Write an IPv6 address without brackets.
      '';
    };

    metricsPort = mkOption {
      type = types.port;
      description = "Port of the Prometheus metrics.";
    };

    tokenHashes = mkOption {
      type = types.attrsOf (types.strMatching "[0-9a-f]{64}");
      example = { laptop = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"; };
      description = ''
        SHA-256 of each machine's token in lowercase hex, by machine name. A name is up to 32 characters
        of `a-z`, `0-9` and `-`, and not `limits`. A token must be random and have at least 128 bits,
        since its hash is readable in the Nix store.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.tokenHashes != { };
        message = "services.claude-usage-hub.tokenHashes needs at least one machine.";
      }
      {
        assertion = lib.allUnique (builtins.attrValues cfg.tokenHashes);
        message = "services.claude-usage-hub.tokenHashes: two machines have the same hash.";
      }
      {
        assertion = cfg.port != cfg.metricsPort;
        message = "services.claude-usage-hub: port and metricsPort must differ.";
      }
    ] ++ map (machine: {
      assertion = builtins.match "[a-z0-9-]{1,32}" machine != null && machine != "limits";
      message = "services.claude-usage-hub.tokenHashes: the machine name '${machine}' must match [a-z0-9-]{1,32} and not be 'limits'.";
    }) (builtins.attrNames cfg.tokenHashes);

    systemd.services.claude-usage-hub = {
      description = "Store of the daily token totals of several machines";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" ];
      wants = [ "network-online.target" ];
      startLimitIntervalSec = 0;
      serviceConfig = {
        ExecStart = utils.escapeSystemdExecArgs ([
          (lib.getExe cfg.package)
          "--listen" (socket cfg.listenAddress cfg.port)
          "--metrics-listen" (socket cfg.metricsAddress cfg.metricsPort)
          "--state-dir" "/var/lib/claude-usage-hub"
        ] ++ lib.mapAttrsToList (machine: hash: "--token-hash=${machine}=${hash}") cfg.tokenHashes);
        DynamicUser = true;
        StateDirectory = "claude-usage-hub";
        StateDirectoryMode = "0700";
        Restart = "always";
        RestartSec = 5;
        ProtectSystem = "strict";
        ProtectHome = true;
        PrivateTmp = true;
        NoNewPrivileges = true;
        RestrictAddressFamilies = "AF_INET AF_INET6";
        CapabilityBoundingSet = "";
        SystemCallArchitectures = "native";
        SystemCallFilter = "@system-service";
        RestrictNamespaces = true;
        LockPersonality = true;
        PrivateDevices = true;
        UMask = "0077";
        MemoryDenyWriteExecute = true;
        MemoryMax = "128M";
        MemorySwapMax = "0";
      };
    };
  };
}
