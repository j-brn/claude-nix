{ config, lib, pkgs, ... }:
let
  cfg = config.claude;
  net = import ../../lib/net.nix cfg.net;
  gid = toString config.users.groups.claude-net.gid;
  nixbldGid = toString config.users.groups.nixbld.gid;
  dockerUid = toString config.users.users.claude-docker.uid;
  # Declares, flushes and refills the chains in one transaction, so a reload never opens a gap or empties the sets.
  # fib daddr type local never matches in the output hook; traffic to the host's own addresses leaves via lo.
  # Fixed-output builds run as nixbld in the host netns, and the jail can request them through nix-daemon.
  ruleset = pkgs.writeText "claude-egress.nft" ''
    table inet claude_egress {
      set onlink4 {
        type ipv4_addr
        flags interval
        auto-merge
      }
      set onlink6 {
        type ipv6_addr
        flags interval
        auto-merge
      }
      chain output {
        type filter hook output priority filter; policy accept;
      }
      chain input {
        type filter hook input priority filter; policy accept;
      }
      chain confine {
      }
    }
    flush chain inet claude_egress output
    flush chain inet claude_egress input
    flush chain inet claude_egress confine
    table inet claude_egress {
      chain input {
        # A container port published on claude-docker or a fixed-output build can listen here while the real service is down; only a listener in user.slice may answer.
        ct state new iifname "lo" tcp dport { ${net.userTcp} } socket cgroupv2 level 1 != "user.slice" counter reject with tcp reset
      }
      chain output {
        # The GitLab MCP server, the claude-mem sync proxy and the review tunnel each hold a token and take a constant bearer, so only the claude-net group (pasta) may connect.
        ct state new ip daddr 127.0.0.1 tcp dport { ${toString net.gitlabPort}, ${toString net.memSyncPort}, ${toString net.reviewPort} } meta skgid != ${gid} reject
        ct state new meta skgid ${gid} jump confine
        ct state new meta skuid ${dockerUid} jump confine
        ct state new meta skgid ${nixbldGid} jump confine
      }
      chain confine {
        ip daddr 127.0.0.53 meta l4proto { tcp, udp } th dport 53 accept
        # The IDE filter proxies bind IPv4 only, so only the docker range is open on ::1.
        meta skgid ${gid} ip daddr 127.0.0.1 tcp dport { ${net.forwardTcp} } accept
        meta skgid ${gid} ip6 daddr ::1 tcp dport { ${net.dockerTcp} } accept
        oifname "lo" reject
        ${lib.optionalString (cfg.egress.excludeInterfaces != [ ]) "oifname { ${lib.concatMapStringsSep ", " builtins.toJSON cfg.egress.excludeInterfaces} } accept"}
        ip daddr { 0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16, 172.16.0.0/12, 192.0.0.0/24, 192.168.0.0/16, 198.18.0.0/15, 224.0.0.0/4, 240.0.0.0/4 } reject
        ip6 daddr { 64:ff9b:1::/48, fe80::/10, fc00::/7, ff00::/8 } reject
        ip daddr @onlink4 reject
        ip6 daddr @onlink6 reject
      }
    }
  '';

  onlinkSync = pkgs.writeShellApplication {
    name = "claude-onlink-sync";
    runtimeInputs = [ pkgs.iproute2 pkgs.nftables pkgs.jq ];
    text = ''
      # A device route wider than /8 or /16, such as a VPN's 0.0.0.0/1, covers the internet rather than a LAN.
      prefixes() {
        ip -j "$1" route show table all type unicast |
          jq -r --argjson min "$2" '[.[] | select(.gateway == null and .dst != "default" and .dev != "lo") | select((.dst | split("/"))[1] // "128" | tonumber >= $min) | .dst] | unique | join(",")'
      }

      v4=$(prefixes -4 8)
      v6=$(prefixes -6 16)
      {
        echo "flush set inet claude_egress onlink4"
        echo "flush set inet claude_egress onlink6"
        [[ -z "$v4" ]] || printf 'add element inet claude_egress onlink4 { %s }\n' "$v4"
        [[ -z "$v6" ]] || printf 'add element inet claude_egress onlink6 { %s }\n' "$v6"
      } | nft -f -
    '';
  };

  # The read timeout re-syncs periodically, covering events lost before ip monitor subscribed.
  onlinkWatch = pkgs.writeShellApplication {
    name = "claude-onlink-watch";
    runtimeInputs = [ pkgs.iproute2 onlinkSync ];
    text = ''
      while true; do
        read -r -t 30 _ || (($? > 128)) || exit 1
        claude-onlink-sync
      done < <(ip monitor route)
    '';
  };
in
{
  config = lib.mkIf cfg.enable {
    # networking.nftables flushes the whole ruleset on every reload, which would drop this table silently.
    assertions = [
      {
        assertion = !config.networking.nftables.enable;
        message = "claude-nix's egress filter loads its own nft table; move it into networking.nftables.tables first.";
      }
      {
        assertion = !(lib.elem "lo" cfg.egress.excludeInterfaces);
        message = "claude.egress.excludeInterfaces must not contain lo; host loopback stays closed to the jail apart from the forwarded ports.";
      }
      {
        assertion = lib.versionAtLeast config.boot.kernelPackages.kernel.version "6.12";
        message = "claude-gateway starts through net-confine, which needs Linux 6.12 or newer; boot.kernelPackages is older.";
      }
      {
        assertion = lib.elem "landlock" config.security.lsm;
        message = "claude-gateway starts through net-confine, which needs Landlock; security.lsm must contain landlock.";
      }
    ];

    # The callback ports of the antigravity and claude logins. A listen without a bind passes net-confine's Landlock rules,
    # so a compromised gateway could take them; the logins bind them explicitly, which still works.
    boot.kernel.sysctl."net.ipv4.ip_local_reserved_ports" = "51121,54545";

    users.groups.claude-net.gid = cfg.egress.gid;

    # Setgid only: pasta runs as the caller with gid claude-net, which the egress table matches.
    security.wrappers.claude-pasta = {
      source = "${pkgs.passt}/bin/pasta";
      owner = "root";
      group = "claude-net";
      setgid = true;
      permissions = "u+rx,g+rx";
    };

    systemd.services.claude-egress = {
      description = "Egress filter for the Claude jail and claude-docker";
      wantedBy = [ "multi-user.target" ];
      # nft resolves the cgroup path at load; if it is missing the unit fails and no jail starts.
      wants = [ "user.slice" ];
      after = [ "user.slice" ];
      before = [ "systemd-user-sessions.service" ];
      reloadIfChanged = true;
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = "${pkgs.nftables}/bin/nft -f ${ruleset}";
        ExecReload = "${pkgs.nftables}/bin/nft -f ${ruleset}";
        ExecStop = "${pkgs.nftables}/bin/nft delete table inet claude_egress";
      };
    };

    # A dead watcher restarts in place, keeping the last sets and claude-docker; once restarts give up, BindsTo stops claude-docker.
    systemd.services.claude-onlink = {
      description = "Keep the Claude egress on-link sets current";
      wantedBy = [ "claude-egress.service" ];
      bindsTo = [ "claude-egress.service" ];
      after = [ "claude-egress.service" ];
      before = [ "systemd-user-sessions.service" ];
      unitConfig = {
        StartLimitIntervalSec = 60;
        StartLimitBurst = 5;
      };
      serviceConfig = {
        ExecStartPre = lib.getExe onlinkSync;
        ExecStart = lib.getExe onlinkWatch;
        Restart = "always";
        RestartMode = "direct";
        RestartSec = 2;
      };
    };
  };
}
