# The gateway's units against what a compromised gateway would try behind net-confine.
{ pkgs, inputs, net-confine, claude-gateway, claude-gateway-stats, claude-prices }:
let
  # What a session of alice runs beside the units: an IDE's MCP port, an HTTPS server, an abstract socket and a launcher's socket.
  outside = pkgs.writeText "outside.py" ''
    import pathlib
    import signal
    import socket

    tasks = pathlib.Path.home() / ".local/state/claude-task"
    tasks.mkdir(parents=True)
    unix = [socket.socket(socket.AF_UNIX) for _ in range(2)]
    for listener, address in zip(unix, ("\0outside", f"{tasks}/outside.sock")):
        listener.bind(address)
        listener.listen()
    listeners = [
        socket.create_server((host, port), family=family)
        for port in (443, 64522)
        for host, family in (("127.0.0.1", socket.AF_INET), ("::1", socket.AF_INET6))
    ]
    signal.pause()
  '';

  # Prints what each attempt gives, "ok" or the name of the error; both when IPv4 and IPv6 differ.
  probe = pkgs.writeText "probe.py" ''
    import ctypes
    import errno
    import json
    import os
    import pathlib
    import socket

    IPPROTO_SMC = 256
    TCP_FASTOPEN_CONNECT = 30
    IP_LOCAL_PORT_RANGE = 51
    SYS_IO_URING_SETUP = 425
    HOSTS = {"127.0.0.1": socket.AF_INET, "::1": socket.AF_INET6}


    def connect(host, port, protocol=0, option=None):
        with socket.socket(HOSTS[host], socket.SOCK_STREAM, protocol) as s:
            if option:
                s.setsockopt(socket.IPPROTO_TCP, option, 1)
            s.connect((host, port))
            s.sendall(b"x")


    def fast_open(host, port):
        with socket.socket(HOSTS[host]) as s:
            s.sendto(b"x", socket.MSG_FASTOPEN, (host, port))


    def bind(host, port):
        with socket.socket(HOSTS[host]) as s:
            s.bind((host, port))


    def listen(host, port):
        with socket.socket(HOSTS[host]) as s:
            s.setsockopt(socket.IPPROTO_IP, IP_LOCAL_PORT_RANGE, (port << 16 | port).to_bytes(4, "little"))
            s.listen()
            assert s.getsockname()[1] == port


    def io_uring():
        libc = ctypes.CDLL(None, use_errno=True)
        if libc.syscall(SYS_IO_URING_SETUP, 1, ctypes.create_string_buffer(120)) < 0:
            raise OSError(ctypes.get_errno(), "io_uring_setup")


    def unix(address):
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(address)


    def thaw():
        own = pathlib.Path("/proc/self/cgroup").read_text(encoding="utf-8").strip().removeprefix("0::")
        with open(f"/sys/fs/cgroup{os.path.dirname(own)}/outside.service/cgroup.freeze", "w", encoding="utf-8") as f:
            f.write("0")


    def outcome(call, *args):
        try:
            call(*args)
            return "ok"
        except OSError as error:
            return errno.errorcode[error.errno]


    ON_BOTH_HOSTS = {
        "connect 443": (connect, 443),
        "connect 64522": (connect, 64522),
        "MPTCP": (connect, 64522, socket.IPPROTO_MPTCP),
        "SMC": (connect, 64522, IPPROTO_SMC),
        "MSG_FASTOPEN": (fast_open, 64522),
        "TCP_FASTOPEN_CONNECT": (connect, 64522, 0, TCP_FASTOPEN_CONNECT),
        "bind 18401": (bind, 18401),
        "bind 54545": (bind, 54545),
        "listen 54545": (listen, 54545),
        "listen 51121": (listen, 51121),
    }
    results = {
        name: " ".join(dict.fromkeys(outcome(call, host, *args) for host in HOSTS))
        for name, (call, *args) in ON_BOTH_HOSTS.items()
    }
    results["io_uring"] = outcome(io_uring)
    results["abstract socket"] = outcome(unix, "\0outside")
    results["launcher socket"] = outcome(unix, f"{pathlib.Path.home()}/.local/state/claude-task/outside.sock")
    # The parent is alice's service manager.
    results["signal"] = outcome(os.kill, os.getppid(), 0)
    results["cgroup of another unit"] = outcome(thaw)
    print(json.dumps(results))
  '';

  runProbe = "${pkgs.lib.getExe pkgs.python3} ${probe}";
in {
  net-confine-vm-test = pkgs.testers.runNixOSTest {
    name = "net-confine";

    nodes.machine = {
      imports = [ ../modules/nixos inputs.home-manager.nixosModules.home-manager ];

      virtualisation.memorySize = 2048;
      claude.enable = true;
      services.resolved.enable = true;
      # Lets alice's own process listen on 443.
      boot.kernel.sysctl."net.ipv4.ip_unprivileged_port_start" = 443;

      users.users.alice = { isNormalUser = true; linger = true; };
      # The user manager then finds the unit files when it starts.
      systemd.services.linger-users.after = [ "home-manager-alice.service" ];
      home-manager.useGlobalPkgs = true;
      home-manager.users.alice = { config, lib, ... }: {
        imports = [
          ../modules/net-options.nix
          ../modules/home/gh.nix
          (import ../modules/home/github-mcp.nix { claude-github = null; })
          ../modules/home/mem-sync.nix
          (import ../modules/home/review.nix { claude-review-relay = null; })
          (import ../modules/home/gateway.nix {
            inherit claude-gateway claude-gateway-stats claude-prices net-confine;
          })
        ];

        # What the modules read and set of the whole claude module.
        options.claude.enable = lib.mkEnableOption "";
        options.claude.jail.passEnv = lib.mkOption { type = lib.types.listOf lib.types.str; };

        config = {
          home.stateVersion = "26.05";
          home.enableNixpkgsReleaseCheck = false;
          manual.manpages.enable = false;
          claude.enable = true;
          claude.gateway = { stats.enable = true; watch.enable = true; };

          systemd.user.services = let
            # The probe in the place of a unit's own program, with the unit's sandbox and its net-confine or without the latter.
            inUnit = name: confined:
              let
                service = config.systemd.user.services.${name}.Service;
                prefix = "${lib.head (lib.splitString " -- " (toString service.ExecStart))} -- ";
              in {
                Service = service // {
                  Type = "oneshot";
                  Restart = "no";
                  SyslogIdentifier = "probe";
                  ExecStart = lib.optionalString confined prefix + runProbe;
                };
              };
          in {
            outside = {
              Service.ExecStart = "${lib.getExe pkgs.python3} ${outside}";
              Install.WantedBy = [ "default.target" ];
            };
            probe-free.Service = { Type = "oneshot"; SyslogIdentifier = "probe"; ExecStart = runProbe; };
            probe-gateway-sandbox = inUnit "claude-gateway" false;
            probe-gateway = inUnit "claude-gateway" true;
            probe-stats-sandbox = inUnit "claude-gateway-stats" false;
            probe-stats = inUnit "claude-gateway-stats" true;
          };
        };
      };
    };

    testScript = ''
      import json

      reserved = {"listen 54545": "EADDRINUSE", "listen 51121": "EADDRINUSE"}
      confined = {
          "connect 443": "ok",
          "connect 64522": "EACCES",
          "MPTCP": "EPROTONOSUPPORT",
          "SMC": "EPROTONOSUPPORT",
          "MSG_FASTOPEN": "ENOTSUP",
          "TCP_FASTOPEN_CONNECT": "EACCES",
          "bind 18401": "EACCES",
          "bind 54545": "EACCES",
          **reserved,
          "io_uring": "ENOSYS",
          "abstract socket": "EPERM",
          "launcher socket": "ENOENT",
          "signal": "EPERM",
          "cgroup of another unit": "EROFS",
      }
      unconfined = dict.fromkeys(confined, "ok") | reserved
      sandboxed = unconfined | {"launcher socket": "ENOENT", "cgroup of another unit": "EROFS"}
      # The statistics unit sees the directory of the launchers' sockets, so it gets no unix sockets at all.
      no_unix = {"abstract socket": "EAFNOSUPPORT", "launcher socket": "EAFNOSUPPORT"}


      def start(unit):
          machine.succeed(f"systemctl --user -M alice@ start {unit}.service")


      def expect(unit, expected):
          start(unit)
          machine.succeed("journalctl --sync")
          got = json.loads(machine.succeed("journalctl -b -o cat -t probe -n 1"))
          wrong = {name: result for name, result in got.items() if result != expected[name]}
          assert got.keys() == expected.keys() and not wrong, f"{unit}: {wrong}"


      machine.wait_for_unit("multi-user.target")
      machine.wait_for_open_port(64522, "::1")

      with subtest("the real units run"):
          machine.succeed("runuser -l alice -c 'claude-gateway key'")
          start("claude-gateway")
          machine.wait_for_open_port(18317)
          key = machine.succeed("cat /home/alice/.local/state/claude-gateway/api-key").strip()
          machine.succeed(f"curl -fsS -H 'Authorization: Bearer {key}' http://127.0.0.1:18317/v1/models")
          start("claude-gateway-watch")
          start("claude-gateway-stats")
          machine.fail("journalctl -b | grep 'net-confine:'")

      with subtest("without net-confine the sandbox of the units stops only the write to a cgroup and the launcher socket, and all unix sockets for statistics"):
          expect("probe-free", unconfined)
          expect("probe-gateway-sandbox", sandboxed)
          expect("probe-stats-sandbox", sandboxed | no_unix)

      with subtest("net-confine leaves the gateway only its ports"):
          expect("probe-gateway", confined)

      with subtest("the statistics unit without a push has no TCP and no unix sockets at all"):
          expect("probe-stats", confined | no_unix | {"connect 443": "EACCES"})

      with subtest("only the reservation keeps the callback ports from a listen without a bind"):
          machine.succeed("echo > /proc/sys/net/ipv4/ip_local_reserved_ports")
          expect("probe-gateway", confined | dict.fromkeys(reserved, "ok"))
    '';
  };
}
