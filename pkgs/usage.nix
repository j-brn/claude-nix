{ pkgs, claude-tools }:
let
  # Copied out of claude-tools, so the server does not carry the other tools.
  usageHub = pkgs.runCommand "claude-usage-hub" { meta.mainProgram = "claude-usage-hub"; } ''
    install -D -m 755 -- ${claude-tools}/bin/claude-usage-hub "$out/bin/claude-usage-hub"
  '';

  tokens = { alpha = "invented-token-alpha"; beta = "invented-token-beta"; };

  vmTest = pkgs.testers.runNixOSTest {
    name = "usage-hub";

    nodes.machine = {
      imports = [ ../modules/nixos/usage-hub.nix ];
      services.claude-usage-hub = {
        enable = true;
        package = usageHub;
        port = 8123;
        metricsPort = 8124;
        tokenHashes = builtins.mapAttrs (_: builtins.hashString "sha256") tokens;
      };
      environment.systemPackages = [ pkgs.curl ];
      users.users.reader.isNormalUser = true;
    };

    testScript = ''
      import hashlib
      import json
      import shlex

      api = "http://127.0.0.1:8123"
      alpha = "-H 'Authorization: Bearer ${tokens.alpha}'"
      beta = "-H 'Authorization: Bearer ${tokens.beta}'"
      row = {"account": "a@example.com", "model": "claude-opus-5-6", "project": "demo",
             "in": 1, "out": 2, "cr": 3, "cw": 4, "un": 0, "calls": 1, "usd_micro": 10}
      body = json.dumps({"rows": [row]}, separators=(",", ":"))


      def started():
          machine.wait_for_unit("claude-usage-hub.service")
          machine.wait_for_open_port(8123)
          machine.wait_for_open_port(8124)


      def status(args):
          return machine.succeed(f"curl -s -o /dev/null -w '%{{http_code}}' {args}").strip()


      def show(prop):
          return machine.succeed(f"systemctl show claude-usage-hub -p {prop} --value").strip()


      def check_stored():
          index = json.loads(machine.succeed(f"curl -fsS {alpha} {api}/v1/usage/index"))
          assert index["machines"]["alpha"]["days"][day] == hashlib.sha256(body.encode()).hexdigest(), index
          machine.succeed(f"curl -fsS {beta} -o /tmp/got.json {api}/v1/usage/days/alpha/{day}")
          machine.succeed("cmp /tmp/day.json /tmp/got.json")


      started()
      day = machine.succeed("date -u +%F").strip()
      machine.succeed(f"printf %s {shlex.quote(body)} > /tmp/day.json")
      put = f"-X PUT -H 'Content-Type: application/json' --data-binary @/tmp/day.json {api}/v1/usage/days/{day}"
      code = status(f"{alpha} {put}")
      assert code.startswith("2"), code
      check_stored()

      code = status(f"-H 'Authorization: Bearer wrong' {api}/v1/usage/index")
      assert code == "401", code

      machine.succeed("curl -fsS http://127.0.0.1:8124/metrics | grep '^claude_usage_tokens{.*machine=\"alpha\"'")
      code = status(f"{api}/metrics")
      assert code in ("401", "404"), code

      machine.succeed("systemctl restart claude-usage-hub.service")
      started()
      check_stored()

      assert show("MemoryMax") == "134217728"
      assert show("MemorySwapMax") == "0"
      uid = int(machine.succeed(f"stat -c %u /proc/{show('MainPID')}"))
      assert 61184 <= uid <= 65519, uid

      machine.succeed(f"test -f /var/lib/claude-usage-hub/alpha/{day}.json")
      machine.fail("runuser -u reader -- ls /var/lib/claude-usage-hub/")
    '';
  };
in {
  claude-usage-hub = usageHub;
  usage-hub-vm-test = vmTest;
}
