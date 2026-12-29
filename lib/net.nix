# Network constants of the Claude jail, shared by the NixOS egress filter and the home-side jail.
# Called with the claude.net option values; with no arguments it gives the defaults.
{
  dockerPorts ? { from = 29000; to = 29999; },
  # Jail-side port and the IDE's own port the host-side filter proxy forwards to.
  ideMcp ? {
    rustrover = { port = 18401; upstream = 64522; };
    phpstorm = { port = 18402; upstream = 64442; };
  },
  gatewayPort ? 18317,
  gitlabPort ? 18501,
  memSyncPort ? 18601,
  reviewPort ? 18701,
  dnsForward ? "169.254.1.1",
}:
rec {
  inherit dockerPorts ideMcp gatewayPort gitlabPort memSyncPort reviewPort dnsForward;
  dockerTcp = "${toString dockerPorts.from}-${toString dockerPorts.to}";
  # Host loopback TCP ports reachable from the jail, as a pasta -T spec that nft also reads inside { }.
  forwardTcp = builtins.concatStringsSep "," ([ dockerTcp (toString gatewayPort) (toString gitlabPort) (toString memSyncPort) (toString reviewPort) ] ++ map (ide: toString ide.port) (builtins.attrValues ideMcp));
  # Host loopback TCP ports whose listener must be a process of a logged-in user: the fixed forwarded ports and the IDE ports the filter proxies connect to.
  userTcp = builtins.concatStringsSep "," (map toString ([ gatewayPort gitlabPort memSyncPort reviewPort ] ++ builtins.concatMap (ide: [ ide.port ide.upstream ]) (builtins.attrValues ideMcp)));
}
