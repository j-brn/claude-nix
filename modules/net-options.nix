# The claude.net options, shared by the home-manager and NixOS sides.
{ lib, ... }:
let
  inherit (lib) mkOption types;
  defaults = import ../lib/net.nix { };
  port = description: mkOption { type = types.port; inherit description; };
in {
  options.claude.net = {
    dockerPorts = {
      from = port "First host loopback TCP port the jail can reach, for ports docker publishes." // { default = defaults.dockerPorts.from; };
      to = port "Last host loopback TCP port the jail can reach, for ports docker publishes." // { default = defaults.dockerPorts.to; };
    };
    ideMcp = mkOption {
      type = types.attrsOf (types.submodule {
        options = {
          port = port "Loopback port the jail reaches the IDE's filtered MCP server on.";
          upstream = port "The IDE's own MCP server port the filter proxy forwards to.";
        };
      });
      default = defaults.ideMcp;
      description = "IDEs whose MCP server the jail reaches through a filtering proxy, keyed by IDE name.";
    };
    gatewayPort = port "Loopback port of the claude-gateway model proxy." // { default = defaults.gatewayPort; };
    gitlabPort = port "Loopback port of the read-only GitLab MCP server." // { default = defaults.gitlabPort; };
    memSyncPort = port "Loopback port of the claude-mem sync proxy." // { default = defaults.memSyncPort; };
    reviewPort = port "Loopback port on which the review tunnel takes registrations." // { default = defaults.reviewPort; };
    dnsForward = mkOption {
      type = types.str;
      default = defaults.dnsForward;
      description = "Address the jail sends DNS queries to; pasta forwards it to the host's resolver.";
    };
  };
}
