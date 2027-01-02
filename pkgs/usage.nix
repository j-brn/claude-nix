{ pkgs, programOnly }:
let
  usageHub = programOnly "claude-usage-hub";
  gatewayStats = programOnly "claude-gateway-stats";

  # LiteLLM is under the MIT licence.
  litellmPrices = pkgs.fetchurl {
    url = "https://raw.githubusercontent.com/BerriAI/litellm/57b259bf418b4c1b5b4fb3736365055bc7293c38/model_prices_and_context_window.json";
    hash = "sha256-YDairlA3SVNGJoDO36QUoXK3RI4ikjAXyt7B7mK3JMM=";
  };

  hetznerModels = (import ../lib/hetzner.nix).models;

  # In pico-dollars per token: {<model>: {rates: {in, out, cr, cw}, tier: {above: <tokens>, rates} or null}}.
  claudePrices = pkgs.runCommand "claude-prices.json" { nativeBuildInputs = [ pkgs.jq ]; } ''
    jq --sort-keys --argjson hetzner ${pkgs.lib.escapeShellArg (builtins.toJSON hetznerModels)} '
      def pico: . * 1e12 | round;
      def rates($above):
        .["input_cost_per_token" + $above] as $in
        | {
            in: $in,
            out: .["output_cost_per_token" + $above],
            cr: .["cache_read_input_token_cost" + $above],
            cw: (.["cache_creation_input_token_cost_above_1hr" + $above] // (2 * $in))
          }
        | map_values(pico);
      with_entries(
        select((.key | startswith("claude-")) and .value.input_cost_per_token > 0 and .value.output_cost_per_token > 0)
        | .value |= (
            [keys[] | capture("^input_cost_per_token_above_(?<thousands>[0-9]+)k_tokens$").thousands] as $tiers
            | if ($tiers | length) > 1 then error("more than one tier") else . end
            | {
                rates: rates(""),
                tier: (if $tiers == [] then null else {above: ($tiers[0] | tonumber * 1000), rates: rates("_above_\($tiers[0])k_tokens")} end)
              }))
      | if has("claude-opus-5-6") then . else error("no price of claude-opus-5-6") end
      # Hetzner lists EUR per million tokens; the number counts as USD, unconverted.
      | . + ($hetzner | map_values({
          rates: ({in: .input, out: .output, cr: .cachedInput, cw: .input} | map_values(. * 1e6 | round)),
          tier: null
        }))
    ' ${litellmPrices} > "$out"
  '';

  # Fails when the price file and what the program reads of it drift apart.
  pricesTest = pkgs.runCommand "gateway-stats-prices-test" { nativeBuildInputs = [ gatewayStats pkgs.jq ]; } ''
    mkdir -p usage/raw projects
    echo '{"auth":"a.json","model":"claude-opus-5-6","sid":"","in":1000,"out":1000,"cr":1000,"cw":1000,"un":0}' \
      > usage/raw/2026-12-28.jsonl
    echo '{"auth":"a.json","model":"zai-org/GLM-5.3","sid":"","in":1000,"out":1000,"cr":1000,"cw":1000,"un":0}' \
      >> usage/raw/2026-12-28.jsonl
    claude-gateway-stats tick --usage usage --state state --projects projects --prices ${claudePrices} --report report
    jq -e '.rows[0].usd_micro == 32200' state/rollup/local/2026-12-28.json
    jq -e '.rows[] | select(.model == "zai-org/GLM-5.3") | .usd_micro == 3938' state/rollup/local/2026-12-28.json
    jq -e --argjson models ${pkgs.lib.escapeShellArg (builtins.toJSON (builtins.attrNames hetznerModels))} \
      '$models - keys == []' ${claudePrices}
    touch "$out"
  '';

  # The platform that loads the dashboard may refuse such keys as secrets, and only when it is applied.
  dashboard = pkgs.runCommand "claude-usage.json" { nativeBuildInputs = [ pkgs.jq ]; } ''
    jq -r '
      (paths as $p | $p[-1]
        | select(type == "string" and (test("token|password|secret|datasourceid"; "i") or . == "renameByName" or . == "excludeByName"))
        | "forbidden key: \($p | map(tostring) | join("."))"),
      (if has("id") then "forbidden top-level key: id" else empty end),
      (.panels[] | ., .targets[]? | select(has("datasource") | not) | "no datasource: \(.title // .refId)"),
      (.. | objects | select(has("datasource")) | .datasource
        | if type == "object" then .uid else . end
        | select(. != "''${datasource}")
        | "fixed or missing datasource uid: \(.)")
    ' ${../dashboards/claude-usage.json} > problems
    if [ -s problems ]; then cat problems >&2; exit 1; fi
    install -m 644 ${../dashboards/claude-usage.json} "$out"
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
  claude-gateway-stats = gatewayStats;
  claude-prices = claudePrices;
  claude-usage-dashboard = dashboard;
  gateway-stats-prices-test = pricesTest;
  usage-hub-vm-test = vmTest;
}
