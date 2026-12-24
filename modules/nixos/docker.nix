{ config, lib, pkgs, ... }:
let
  cfg = config.claude;
  inherit (cfg.net) dockerPorts;
  # dockerd allocates published ports from its own netns range, and the jail forwards only this range.
  dockerdPortRange = pkgs.writeShellApplication {
    name = "dockerd-port-range";
    text = ''
      echo "${toString dockerPorts.from} ${toString dockerPorts.to}" >/proc/sys/net/ipv4/ip_local_port_range
      exec ${config.virtualisation.docker.package}/bin/dockerd "$@"
    '';
  };

  # Group 0 inside the rootless user namespace maps to claude-docker, so the socket lands on
  # claude-docker:claude-docker 0660 without a root step that would follow a planted symlink.
  daemonSettings = (pkgs.formats.json { }).generate "daemon.json" {
    ip = "127.0.0.1";
    group = "0";
    # /run/systemd/system survives the /run copy-up, so moby would pick the systemd driver without a bus.
    exec-opts = [ "native.cgroupdriver=cgroupfs" ];
  };

  # rootlesskit listens in the host netns, so -p 0.0.0.0:N:80 opens N on every interface; only lo, where pasta
  # delivers the jail's ports, may reach it. nft resolves the cgroup path to an id at load, so each start reloads it.
  inbound = pkgs.writeText "claude-docker-inbound.nft" ''
    table inet claude_docker_inbound
    delete table inet claude_docker_inbound
    table inet claude_docker_inbound {
      chain input {
        type filter hook input priority filter; policy accept;
        ct state new iifname != "lo" socket cgroupv2 level 2 "system.slice/claude-docker.service" drop
      }
    }
  '';
in
{
  config = lib.mkIf cfg.enable {
    users.users.claude-docker = {
      isSystemUser = true;
      # Fixed so the egress ruleset can match it; an allocated uid is unknown at eval time.
      uid = cfg.docker.uid;
      group = "claude-docker";
      autoSubUidGidRange = true;
      home = "/var/lib/claude-docker";
      # An exec bind mount over it, such as nix-mineral's, needs the directory before the service's StateDirectory exists.
      createHome = true;
    };
    users.groups.claude-docker = { };

    # slirp4netns's sandbox keeps only /etc and /run, so the /etc/static hop into /nix/store breaks its DNS forwarder.
    environment.etc."resolv.conf".mode = "direct-symlink";

    # The daemon's netns belongs to a non-init user namespace, which cannot autoload these.
    boot.kernelModules = [ "nft_chain_nat" "nft_compat" "xt_addrtype" "xt_conntrack" "xt_MASQUERADE" ];

    # Rootless daemon for the Claude jail: its socket is not root-equivalent like /run/docker/docker.sock.
    systemd.services.claude-docker = {
      description = "Rootless Docker daemon for Claude sessions";
      wantedBy = [ "multi-user.target" ];
      bindsTo = [ "claude-onlink.service" ];
      after = [ "claude-onlink.service" ];
      # newuidmap and newgidmap need their file capabilities, which only the wrappers carry.
      path = [ "/run/wrappers" ];
      environment = {
        XDG_RUNTIME_DIR = "/run/claude-docker";
        # Detached netns runs dockerd in the host netns, so --net=host would reach host loopback.
        DOCKERD_ROOTLESS_ROOTLESSKIT_DETACH_NETNS = "false";
        # Without its own PID namespace, -v /proc:/hp or --pid=host would list every host process.
        DOCKERD_ROOTLESS_ROOTLESSKIT_FLAGS = "--pidns";
        # The inbound drop rule matches listeners in this unit's cgroup; pasta or another port driver would move them into a child.
        DOCKERD_ROOTLESS_ROOTLESSKIT_NET = "slirp4netns";
        DOCKERD_ROOTLESS_ROOTLESSKIT_PORT_DRIVER = "builtin";
        DOCKERD = lib.getExe dockerdPortRange;
      };
      unitConfig = {
        StartLimitInterval = "60s";
        StartLimitBurst = 3;
      };
      serviceConfig = {
        User = "claude-docker";
        Type = "notify";
        ExecStartPre = [
          "+${pkgs.nftables}/bin/nft -f ${inbound}"
          # PIDs restart in dockerd's own PID namespace, so a pid file left by a crash names a live process.
          "${pkgs.coreutils}/bin/rm -f /run/claude-docker/docker.pid /run/claude-docker/docker/containerd/containerd.pid"
        ];
        ExecStart = "${config.virtualisation.docker.package}/bin/dockerd-rootless --config-file=${daemonSettings}";
        ExecStopPost = "-+${pkgs.nftables}/bin/nft delete table inet claude_docker_inbound";
        ExecReload = "${pkgs.procps}/bin/kill -s HUP $MAINPID";
        TimeoutSec = 0;
        RestartSec = 2;
        Restart = "always";
        LimitNOFILE = "infinity";
        LimitNPROC = "infinity";
        LimitCORE = "infinity";
        Delegate = true;
        NotifyAccess = "all";
        KillMode = "mixed";

        RuntimeDirectory = "claude-docker";
        RuntimeDirectoryMode = "0750";
        # Running jails bind this directory; recreating it would leave them without docker.sock.
        RuntimeDirectoryPreserve = "yes";
        StateDirectory = "claude-docker";
        StateDirectoryMode = "0700";

        # No NoNewPrivileges, PrivateDevices, PrivateUsers, RestrictNamespaces, SystemCallFilter or
        # Protect{KernelTunables,ControlGroups,Proc}: they break newuidmap, /dev/net/tun, sysctl or runc.
        ProtectHome = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        # greetd's socket name carries its pid, so it cannot be listed. resolved's stub files stay readable for slirp4netns.
        InaccessiblePaths = [
          "/run/dbus" "-/run/NetworkManager" "-/run/docker" "-/run/pcscd"
          "-/run/clamav" "-/run/nscd" "-/run/polkit" "-/run/avahi-daemon"
          "-/run/systemd/resolve/io.systemd.Resolve" "-/run/systemd/resolve/io.systemd.Resolve.Monitor"
        ] ++ import ../../lib/secrets.nix;
        MemoryMax = cfg.docker.memoryMax;
        TasksMax = 4096;
      };
    };
  };
}
