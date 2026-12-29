{ pkgs, inputs, programOnly }:
let
  relay = programOnly "claude-review-relay";

  publicHost = "review.example.com";
  frameHost = "review-frame.example.com";
  token = "invented-token-alpha";
  id = "0123456789abcdef";
  frame = "fedcba9876543210fedcba9876543210";
  ports = { shell = 8123; frame = 8124; tunnel = 8125; nginx = 8080; container = 29100; };

  certificate = pkgs.runCommand "review-relay-test-certificate" { nativeBuildInputs = [ pkgs.minica ]; } ''
    mkdir -- "$out"
    minica --ca-cert "$out/ca.pem" --ca-key ca-key.pem --domains ${publicHost},${frameHost}
    cp -- ${publicHost}/cert.pem ${publicHost}/key.pem "$out"
  '';

  container = pkgs.writeText "review-container.py" ''
    import time
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def begin(self, content_type, *headers):
            self.send_response(200)
            self.send_header("Review-Id", "${id}")
            self.send_header("Content-Type", content_type)
            for name, value in headers:
                self.send_header(name, value)
            self.end_headers()

        def answer(self, body):
            self.begin("text/plain", ("Content-Length", str(len(body))))
            self.wfile.write(body)

        def do_GET(self):
            if self.path.endswith("/events"):
                self.close_connection = True
                self.begin("text/event-stream", ("Connection", "close"))
                self.wfile.write(b"data: first\n\n")
                time.sleep(3600)
            else:
                self.answer(f"GET {self.path}".encode())

        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            self.answer(f"POST {self.path} ".encode() + body)


    ThreadingHTTPServer(("127.0.0.1", ${toString ports.container}), Handler).serve_forever()
  '';

  vmTest = pkgs.testers.runNixOSTest {
    name = "review-relay";

    nodes.machine = { config, lib, ... }: {
      imports = [ ../modules/nixos/review-relay.nix inputs.home-manager.nixosModules.home-manager ];

      services.claude-review-relay = {
        enable = true;
        package = relay;
        shellPort = ports.shell;
        framePort = ports.frame;
        tunnelPort = ports.tunnel;
        inherit publicHost frameHost;
        tokenHashes.alpha = builtins.hashString "sha256" token;
      };

      services.nginx = {
        enable = true;
        recommendedProxySettings = true;
        defaultListenAddresses = [ "127.0.0.1" ];
        defaultHTTPListenPort = ports.nginx;
        # The paths carry review tokens and frame labels.
        commonHttpConfig = "access_log off;";
        virtualHosts = let
          reviewHost = locations: {
            inherit locations;
            extraConfig = ''
              proxy_read_timeout 1h;
              proxy_buffering off;
              client_max_body_size 4m;
            '';
          };
          to = port: { proxyPass = "http://127.0.0.1:${toString port}"; };
        in {
          default = { default = true; locations."/".return = "404"; };
          ${publicHost} = reviewHost {
            "/_tunnel/" = to ports.tunnel // { proxyWebsockets = true; };
            # A real deployment puts a sign-in here, such as oauth2-proxy.
            "/" = to ports.shell;
          };
          ${frameHost} = reviewHost { "/" = to ports.frame; };
        };
      };

      services.traefik = {
        enable = true;
        staticConfigOptions.entryPoints.websecure = {
          address = ":443";
          # Shorter than the time a tunnel idles in the test.
          transport.respondingTimeouts.readTimeout = "20s";
        };
        dynamicConfigOptions = {
          tls.certificates = [ { certFile = "${certificate}/cert.pem"; keyFile = "${certificate}/key.pem"; } ];
          http.routers.review = {
            rule = "Host(`${publicHost}`) || Host(`${frameHost}`)";
            service = "nginx";
            tls = { };
          };
          http.services.nginx.loadBalancer.servers = [ { url = "http://127.0.0.1:${toString ports.nginx}"; } ];
        };
      };

      networking.hosts."127.0.0.1" = [ publicHost frameHost ];
      security.pki.certificateFiles = [ "${certificate}/ca.pem" ];

      systemd.services.review-container = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${lib.getExe pkgs.python3} ${container}";
      };

      # Below a directory that the user unit masks, as with sops-nix.
      systemd.tmpfiles.settings.review-token."/run/secrets/claude-review/token".f = { user = "alice"; mode = "0400"; argument = token; };

      users.users.alice = { isNormalUser = true; linger = true; };
      # The user manager then finds the unit files when it starts.
      systemd.services.linger-users.after = [ "home-manager-alice.service" ];
      home-manager.useGlobalPkgs = true;
      home-manager.users.alice = {
        imports = [
          ../modules/net-options.nix
          (import ../modules/home/review.nix { claude-review-relay = relay; })
          # What the module reads and sets of the whole claude module.
          ({ lib, ... }: {
            options.claude.enable = lib.mkEnableOption "";
            options.claude.jail.passEnv = lib.mkOption { type = lib.types.listOf lib.types.str; };
          })
        ];
        home.stateVersion = config.system.nixos.release;
        home.enableNixpkgsReleaseCheck = false;
        manual.manpages.enable = false;
        claude.enable = true;
        claude.review = {
          enable = true;
          url = "https://${publicHost}";
          frameUrl = "https://${frameHost}";
          tokenFile = "/run/secrets/claude-review/token";
        };
      };
    };

    testScript = { nodes, ... }: ''
      import json
      import time

      shell = "https://${publicHost}/${id}"
      frame = "https://${frameHost}/${frame}"
      control = "http://127.0.0.1:${toString nodes.machine.home-manager.users.alice.claude.net.reviewPort}/v1/reviews/${id}"
      bearer = "-H 'Authorization: Bearer claude-jail'"
      registration = json.dumps({"port": ${toString ports.container}, "frame": "${frame}"})
      put = f"-X PUT -H 'Content-Type: application/json' -d '{registration}' {control}"
      state = "/home/alice/.local/state/claude-review-tunnel"


      def status(args):
          return machine.succeed(f"curl -sS -o /dev/null -w '%{{http_code}}' {args}").strip()


      def expect(code, args):
          got = status(args)
          assert got == code, f"{args}: {got}"


      def eventually(code, args):
          machine.wait_until_succeeds(f"test $(curl -sS -o /dev/null -w '%{{http_code}}' {args}) = {code}", timeout=60)


      def check_unit(show, protect_home):
          def value(prop):
              return machine.succeed(f"systemctl {show} -p {prop} --value").strip()

          assert value("ProtectSystem") == "strict"
          assert value("ProtectHome") == protect_home
          assert value("NoNewPrivileges") == "yes"
          assert set(value("RestrictAddressFamilies").split()) == {"AF_INET", "AF_INET6"}
          assert value("SystemCallFilter") != ""
          assert value("LimitNOFILE") == "8192"
          assert value("MemoryMax") == "536870912"
          return value


      def answers():
          machine.wait_until_succeeds(f"curl -fsS {shell}/page | grep -Fx 'GET /${id}/page'", timeout=60)


      def tunnels():
          listed = machine.succeed("ss -Htn state established 'sport = :${toString ports.tunnel}'")
          return sorted(line.split()[3] for line in listed.splitlines())


      for unit in ["claude-review-relay", "nginx", "traefik", "review-container"]:
          machine.wait_for_unit(f"{unit}.service")
      for port in [443, ${toString ports.nginx}, ${toString ports.shell}, ${toString ports.frame}, ${toString ports.tunnel}, ${toString ports.container}]:
          machine.wait_for_open_port(port)
      machine.wait_for_open_port(${toString nodes.machine.home-manager.users.alice.claude.net.reviewPort})

      with subtest("only a known token and the jail's bearer are taken"):
          upgrade = "-H 'Connection: Upgrade' -H 'Upgrade: review-tunnel'"
          # Traefik opens its port before it has loaded the routes.
          eventually("401", f"--http1.1 {upgrade} -H 'Authorization: Bearer wrong' https://${publicHost}/_tunnel/${id}")
          expect("401", f"-H 'Authorization: Bearer wrong' {put}")
          expect("404", f"{shell}/page")

      with subtest("a registered review answers on both hosts"):
          expect("200", f"{bearer} {put}")
          answers()
          got = machine.succeed(f"curl -fsS -D /tmp/headers {frame}/design")
          assert got == "GET /${frame}/design", got
          machine.succeed("grep -i '^content-security-policy: sandbox allow-scripts; frame-ancestors https://${publicHost}' /tmp/headers")

      with subtest("an event arrives while the response is open"):
          code, got = machine.execute(f"curl -sSN --max-time 5 {shell}/events")
          assert code == 28 and got == "data: first\n\n", f"{code}: {got}"

      with subtest("idle tunnels outlive the timeouts of the proxies"):
          machine.wait_until_succeeds("test $(ss -Htn state established 'sport = :${toString ports.tunnel}' | wc -l) = 8", timeout=60)
          before = tunnels()
          time.sleep(70)
          assert tunnels() == before, f"{before} became {tunnels()}"
          got = machine.succeed(f"curl -fsS -d verdict {shell}/finish")
          assert got == "POST /${id}/finish verdict", got

      with subtest("the tunnels come back after a restart of the relay"):
          machine.succeed("systemctl restart claude-review-relay.service")
          answers()

      with subtest("the reviews outlive a restart of the user unit"):
          machine.succeed("systemctl --user -M alice@ restart claude-review-tunnel.service")
          answers()
          assert machine.succeed(f"stat -c '%a %U' {state} {state}/reviews.json") == "700 alice\n600 alice\n"

      with subtest("a removed review is gone"):
          code = status(f"-X DELETE {bearer} {control}")
          assert code.startswith("2"), code
          eventually("404", f"{shell}/page")

      with subtest("the relay is confined"):
          show = check_unit("show claude-review-relay", "yes")
          assert show("CapabilityBoundingSet") == ""
          assert show("MemorySwapMax") == "0"
          assert show("StateDirectory") == ""
          uid = int(machine.succeed(f"stat -c %u /proc/{show('MainPID')}"))
          assert 61184 <= uid <= 65519, uid

      with subtest("the user unit is confined"):
          check_unit("--user -M alice@ show claude-review-tunnel", "tmpfs")
    '';
  };
in {
  claude-review-relay = relay;
  review-relay-vm-test = vmTest;
}
