# The NixOS side of the Claude jail: the egress filter and the rootless docker daemon for jailed sessions.
{ config, lib, options, ... }:
let
  inherit (lib) mkOption types;
  cfg = config.claude;
in {
  imports = [
    ../net-options.nix
    ./egress.nix
    ./docker.nix
  ];

  options.claude = {
    enable = lib.mkEnableOption "the Claude jail's egress filter and rootless docker daemon";

    docker = {
      uid = mkOption {
        type = types.ints.positive;
        default = 900;
        description = "Fixed uid of the claude-docker user, which the egress filter confines.";
      };
      memoryMax = mkOption {
        type = types.strMatching "[0-9]+[KMGTPE%]?|infinity";
        default = "8G";
        description = "systemd MemoryMax of the claude-docker daemon and its containers.";
      };
    };

    egress = {
      gid = mkOption {
        type = types.ints.positive;
        default = 901;
        description = "Fixed gid of the claude-net group the jail's pasta runs with, which the egress filter confines.";
      };
      excludeInterfaces = mkOption {
        type = types.listOf (types.strMatching "[A-Za-z0-9_.-]{1,15}");
        default = [ ];
        example = [ "vpn-work" ];
        description = "Interfaces such as a work VPN that the jail, claude-docker and fixed-output builds may use without any address filter, private ranges included.";
      };
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [ (lib.optionalAttrs (options ? home-manager) {
    # Users without the claude-nix home module have no claude.net to set.
    home-manager.sharedModules = [ ({ options, ... }: {
      config = lib.optionalAttrs (options ? claude.net) { claude.net = lib.mkDefault cfg.net; };
    }) ];

    # Claude Code reads modelPricing only from managed settings, so the Hetzner prices live here.
    environment.etc."claude-code/managed-settings.json" =
      lib.mkIf (lib.any (user: (user.claude.hetzner.keyFile or null) != null) (lib.attrValues config.home-manager.users)) {
        text = builtins.toJSON {
          modelPricing.overrides = lib.mapAttrs (_: m: {
            inherit (m) input output;
            cacheRead = m.cachedInput;
            cacheWrite = m.input;
          }) (import ../../lib/hetzner.nix).models;
        };
      };
  }) {
    # Bare-repo discovery lets a jail-written repo root run its config (core.fsmonitor) on host git.
    programs.git.enable = lib.mkDefault true;
    programs.git.config.safe.bareRepository = "explicit";

    assertions = [
      {
        assertion = cfg.net.dockerPorts.from <= cfg.net.dockerPorts.to;
        message = "claude.net.dockerPorts.from must not exceed claude.net.dockerPorts.to; the egress ruleset would fail to load while pasta still runs.";
      }
    ] ++ lib.optionals (options ? home-manager) (lib.mapAttrsToList (name: user: {
      assertion = !(user.claude.enable or false) || user.claude.net == cfg.net;
      message = "home-manager.users.${name}.claude.net differs from the NixOS claude.net; the jail and its egress filter must use the same values.";
    }) config.home-manager.users);
  } ]);
}
