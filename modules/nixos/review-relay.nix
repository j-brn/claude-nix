{ config, lib, utils, ... }:
let
  inherit (lib) mkOption types;
  cfg = config.services.claude-review-relay;
  tokenHashes = import ../../lib/token-hashes.nix { inherit lib; };

  loopbackPort = description: mkOption { type = types.port; inherit description; };
  host = description: example: mkOption {
    type = types.strMatching "[a-z0-9]([a-z0-9.-]*[a-z0-9])?";
    inherit description example;
  };
in {
  options.services.claude-review-relay = {
    enable = lib.mkEnableOption "the relay that gives review pages on other machines a public address";

    package = mkOption {
      type = types.package;
      description = "Package whose main program is `claude-review-relay`. The flake's `nixosModules.review-relay` sets it to the flake's own package.";
    };

    shellPort = loopbackPort ''
      Loopback port of the review pages. The relay asks for no sign-in here, so the reverse proxy has to
      put one in front of every request of `publicHost` outside `/_tunnel/`. It must not log these
      requests, since their URLs carry the token of the review.
    '';

    framePort = loopbackPort ''
      Loopback port of the framed designs, to which the reverse proxy sends `frameHost` without a sign-in.
      It must not log these requests, since their URLs carry the label of the frame, which is all that
      protects a design.
    '';

    tunnelPort = loopbackPort ''
      Loopback port the machines connect to with their tokens. The reverse proxy sends it `/_tunnel/` of
      `publicHost` without a sign-in, over HTTP/1.1 and with the `Connection` and `Upgrade` headers.
      It must let a connection idle for more than 5 minutes.
    '';

    publicHost = host "Host name of the review pages, without a scheme or port." "review.example.com";

    frameHost = host "Host name of the framed designs, without a scheme or port. It must differ from `publicHost`, so that a design runs in another origin than the review page." "review-frame.example.com";

    tokenHashes = tokenHashes.option;
  };

  config = lib.mkIf cfg.enable {
    assertions = tokenHashes.assertions "services.claude-review-relay.tokenHashes" cfg.tokenHashes ++ [
      {
        assertion = lib.allUnique [ cfg.shellPort cfg.framePort cfg.tunnelPort ];
        message = "services.claude-review-relay: shellPort, framePort and tunnelPort must differ.";
      }
      {
        assertion = cfg.publicHost != cfg.frameHost;
        message = "services.claude-review-relay: publicHost and frameHost must differ.";
      }
    ];

    systemd.services.claude-review-relay = {
      description = "Relay for review pages on other machines";
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
      startLimitIntervalSec = 0;
      serviceConfig = {
        ExecStart = utils.escapeSystemdExecArgs ([
          (lib.getExe cfg.package)
          "serve"
          "--tunnel-listen" "127.0.0.1:${toString cfg.tunnelPort}"
          "--shell-listen" "127.0.0.1:${toString cfg.shellPort}"
          "--frame-listen" "127.0.0.1:${toString cfg.framePort}"
          "--public-host" cfg.publicHost
          "--frame-host" cfg.frameHost
        ] ++ tokenHashes.arguments cfg.tokenHashes);
        DynamicUser = true;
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
        # A relayed request holds two sockets, and 16 reviews with 32 connections each exceed the default of 1024.
        LimitNOFILE = 8192;
        MemoryMax = "512M";
        MemorySwapMax = "0";
      };
    };
  };
}
