# Getting started

This page takes a NixOS flake with Home Manager to a first session in the jail.

## Requirements

- NixOS on `x86_64-linux` with Home Manager. This page uses Home Manager as a NixOS module. With a standalone Home Manager, set the same [`claude.net`](reference/home-manager.md#claudenetdockerportsfrom) values on both sides, since nothing passes them on.
- Linux 6.12 or newer with Landlock active. NixOS has Landlock active by default. The NixOS module checks both, because the [gateway](gateway.md) needs them.
- `networking.nftables.enable` off. The egress filter loads a table of its own, which a reload that flushes the ruleset would drop, so the module refuses the option.
- `/etc/resolv.conf` provided through `environment.etc` instead of resolvconf, the NixOS default. `services.resolved.enable = true` does that. The module configures that `environment.etc` entry, so the evaluation fails with resolvconf.

The home module alone is not enough. `claude` then does not start: `Fatal: claude-egress is not active; the jail's egress would be unfiltered.` Nothing checks the kernel either, so on a kernel older than 6.12 or without Landlock the gateway's units fail at their start. And without the NixOS module's rule, any local process can use the loopback ports of the GitLab, memory sync and review services when they are on.

## Configure the system

Add the input, import the NixOS module and a home module, and put your user into the groups `claude-net` and `claude-docker`. Replace `myhost` and `alice`, and keep your own hardware configuration and `system.stateVersion`.

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    claude-nix.url = "github:j-brn/claude-nix";
  };

  outputs = { nixpkgs, home-manager, claude-nix, ... }: {
    nixosConfigurations.myhost = nixpkgs.lib.nixosSystem {
      modules = [
        ./configuration.nix
        claude-nix.nixosModules.default
        home-manager.nixosModules.home-manager
        {
          claude.enable = true;
          services.resolved.enable = true;
          nix.settings.experimental-features = [ "nix-command" "flakes" ];

          # Claude Code is unfree, and so is a language server of the profile.
          nixpkgs.config.allowUnfreePredicate = pkg:
            builtins.elem (nixpkgs.lib.getName pkg) [ "claude-code" "intelephense" ];

          users.users.alice = {
            isNormalUser = true;
            extraGroups = [ "claude-net" "claude-docker" ];
          };

          home-manager.useGlobalPkgs = true;
          home-manager.users.alice = {
            imports = [ claude-nix.homeModules.profile ];
            claude.enable = true;
            home.stateVersion = "26.05";
          };
        }
      ];
    };
  };
}
```

`homeModules.profile` adds one person's instructions, agents, skills, hooks and settings. Import `homeModules.default` instead for the jail alone; then you can drop `intelephense` from the list. [The profile](profile.md) lists what you get.

The modules do not add your user to the groups. Without `claude-net` the jail has no network, and without `claude-docker` it has no docker.

> [!WARNING]
> Keep your user and its groups, such as `@wheel`, out of `nix.settings.trusted-users`. The jail reaches the Nix daemon as your user, so a session could otherwise make the daemon run a script as root, outside the jail. See [Persistence and host tools](security/host-tools.md).

The jail trusts no SSH host key until you list it in [`claude.jail.knownHosts`](reference/home-manager.md#claudejailknownhosts). Git over SSH needs that. By default, listing a host also lets every session read, and send out, every repository your SSH agent's keys can read there, without a prompt. [`claude.jail.sshFetchMode = "prompt"`](reference/home-manager.md#claudejailsshfetchmode) asks for each login instead. See [Network and SSH](security/network-ssh.md).

## Existing Claude Code settings

Home Manager activation takes over the top-level keys of `~/.claude/settings.json` that the module or the profile sets, and replaces each of them as a whole. Keep a copy of the file before you switch, and put your own rules into [`claude.settings`](reference/home-manager.md#claudesettings).

| Home module | Keys replaced |
| --- | --- |
| `homeModules.default` | Only the keys you set in `claude.settings`, none by default. |
| `homeModules.profile` | `agentPushNotifEnabled`, `attribution`, `autoCompactWindow`, `autoMode`, `bashOutputMaxChars`, `effortLevel`, `enabledPlugins`, `env`, `extraKnownMarketplaces`, `hooks`, `idleCompaction`, `modelSettings`, `outputStyle`, `permissions`, `skipWorkflowUsageWarning`, `spinnerTipsEnabled`, `statusLine`, `subagentStatusLine`, `syncClaudeAiSkills`, `theme`, `timeFormat`, and those you set in `claude.settings`. |

## Switch

```sh
sudo nixos-rebuild switch --flake .#myhost
```

Then reboot, so that your login and your user manager have the new groups. A user manager that keeps running, for example through linger, has the new groups only after it restarts.

Check the groups, the three services and that your user is not a trusted user of Nix:

```sh
id -nG
systemctl status claude-egress claude-onlink claude-docker
nix config show trusted-users
```

## Log in and start a session

1. Make sure that [`claude.projectsDir`](reference/home-manager.md#claudeprojectsdir), `~/Code` by default, exists, since the hourly `agent-sweep` unit binds it. Create it, or set the option to the directory that holds your repositories.
2. Change into a repository below your home directory. A session cannot start in `claude.projectsDir` or in a directory above it.
3. Run `claude`.
4. Log in when Claude Code asks for it, or run `/login`. Open the URL it shows in your browser, and paste the code back into the session.

With the profile, sessions start in plan mode, also with an existing `~/.claude/settings.json`. [The profile](profile.md#change-or-switch-off-parts) says how to change that.

To sign in through the [gateway](gateway.md) instead, run `claude-gateway login` on the host and start the session with `CLAUDE_GATEWAY=1 claude`.

[Sessions](sessions.md) explains the terminal the session runs in and its keys.

## Check the network

In the session, a leading `!` runs a command inside the jail.

```sh
! curl -sSI https://cache.nixos.org
! nix run nixpkgs#docker-client -- info
```

The jail has the docker daemon but the modules install no `docker` command, so the second line takes one from nixpkgs.

| Symptom | Cause and next step |
| --- | --- |
| The start fails with `Fatal: no default route in the jail after 10 s.` | The jail's network did not attach. Check that `id -nG` lists `claude-net`, then read `journalctl --user -t claude-jail-net` on the host. |
| The start fails with `Fatal: claude-egress is not active; …`, or the same for `claude-onlink` | Read `systemctl status claude-egress claude-onlink`. |
| `info` reports no permission on the socket | Your user manager does not have the group `claude-docker`. Check the groups and reboot. |
| `info` finds no daemon | Read `systemctl status claude-docker`. |
