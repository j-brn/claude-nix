{ agent-sweep }:
{ config, lib, pkgs, ... }:
let
  inherit (lib) mkOption types;
  cfg = config.claude.agentSweep;
  # Manual runs and the timer get the same policy.
  wrapper = pkgs.writeShellApplication {
    name = "agent-sweep";
    text = ''
      export AGENT_SWEEP_IDLE_HOURS=${toString cfg.idleHours}
      export AGENT_SWEEP_CARGO_DAYS=${toString cfg.cargoSweepDays}
      export AGENT_SWEEP_BRANCHES=${lib.escapeShellArg (lib.concatStringsSep ":" cfg.defaultBranches)}
      exec ${lib.getExe' agent-sweep "agent-sweep"} "$@"
    '';
  };
in
{
  options.claude.agentSweep = {
    idleHours = mkOption {
      type = types.ints.positive;
      default = 24;
      description = "Hours a linked worktree must go without a change before agent-sweep strips its build output or removes it.";
    };
    cargoSweepDays = mkOption {
      type = types.ints.positive;
      default = 7;
      description = "Age in days at which agent-sweep deletes cargo build output in main checkouts, unless a newer build depends on it. For cargo before 1.100 it leaves the choice to `cargo sweep --time`, apart from incremental data.";
    };
    defaultBranches = mkOption {
      type = types.nonEmptyListOf (types.strMatching "refs/[^[:space:]:\"'\\\\%]+");
      default = [ "refs/remotes/origin/HEAD" "refs/heads/main" "refs/heads/master" ];
      description = "Full ref names, in order of preference; agent-sweep removes a clean idle worktree only when its HEAD is merged into the first of them the repository has.";
    };
  };

  config = lib.mkIf config.claude.enable {
    home.packages = [ wrapper ];

    systemd.user = {
      services.agent-sweep = {
        Unit.Description = "Reclaim disk space from idle agent worktrees";
        Service = {
          Type = "oneshot";
          ExecStart = "${lib.getExe wrapper} ${config.claude.projectsDir}";
          Nice = 19;
          IOSchedulingClass = "idle";
          # Ends a run that planted files make endless before the timer starts the next one.
          TimeoutStartSec = "45min";
          MemoryMax = "2G";
          # The sweep goes on when only one of its git or cargo processes runs out of memory.
          OOMPolicy = "continue";
          NoNewPrivileges = true;
          LockPersonality = true;
          RestrictAddressFamilies = "AF_UNIX";
          # Limits what a git filter, config or symlink planted in a repo can reach when the sweep
          # runs it; git and cargo get their own PID namespace, so /proc shows no host processes.
          ProtectSystem = "strict";
          ProtectHome = "tmpfs";
          BindPaths = config.claude.projectsDir;
          # The scan reads there which repository a running job or session uses.
          BindReadOnlyPaths = "-%h/.local/state/claude-job -%t/claude-session";
          PrivateTmp = true;
          PrivateNetwork = true;
          # A host /dev would let a planted filter write input events through the user's groups.
          PrivateDevices = true;
          KeyringMode = "private";
          ProtectControlGroups = true;
          # No ProtectKernelTunables, ProtectProc or ProcSubset: their /proc overmounts make
          # the kernel refuse the worker's own /proc mount.
          TemporaryFileSystem = "/run";
          InaccessiblePaths = "-/nix/var/nix/daemon-socket -/dev/pts -/var/lib/systemd/coredump -/var/log/journal";
        };
      };

      timers.agent-sweep = {
        Unit.Description = "Run agent-sweep hourly";
        Timer = {
          OnCalendar = "hourly";
          Persistent = true;
        };
        Install.WantedBy = [ "timers.target" ];
      };
    };
  };
}
