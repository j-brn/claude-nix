# Tests the claude-mem sync end to end: against a hub of its own, or with `live HUB_URL TOKEN_FILE` against a running one.
{ lib, callPackage, writeShellApplication, writeText, bash, bun, caddy, openssl, postgresql, bubblewrap, util-linux, clientWith }:
let
  # A client carries its port and data directory, so both are fixed; the driver refuses a directory that exists.
  root = "/tmp/claude-mem-sync-test";
  ports = { a = 18611; b = 18612; };
  client = port: name: clientWith { inherit port; dataDir = "${root}/${name}"; excludeProjects = [ "private_notes" ]; };
  config = writeText "claude-mem-sync-test.json" (builtins.toJSON {
    inherit root ports;
    clients = {
      a = client ports.a "a";
      b = client ports.b "b";
      lock = client ports.a "lock";
      off = clientWith null;
    };
    hub = lib.getExe (callPackage ../claude-mem-sync-hub { });
    deviceId = lib.getExe (callPackage ../claude-mem-device-id.nix { });
    caddyfile = "${../../modules/home/mem-sync.Caddyfile}";
  });
in
writeShellApplication {
  name = "claude-mem-sync-test";
  runtimeInputs = [ bash bun caddy openssl postgresql bubblewrap util-linux ];
  # Bun sends even loopback requests through a proxy named in the environment.
  runtimeEnv.no_proxy = "127.0.0.1";
  text = ''
    exec bun run --no-install --no-env-file --config=/dev/null ${./main.ts} ${config} "$@"
  '';
}
