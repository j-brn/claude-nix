# Getting started

This page takes a NixOS flake with Home Manager to a first session in the jail.

## Requirements

- NixOS on `x86_64-linux` with Home Manager. This page uses Home Manager as a NixOS module. With a standalone Home Manager, set the same [`claude.net`](reference/home-manager.md#claudenetdockerportsfrom) values on both sides, since nothing passes them on.
- Linux 6.12 or newer with Landlock active. NixOS has Landlock active by default. The NixOS module checks both, because the [gateway](gateway.md) needs them.
- `networking.nftables.enable` off. The egress filter, the nftables rules that limit what the jail reaches on the network, loads a table of its own. A reload that flushes the ruleset would drop it, so the module refuses the option.
- `/etc/resolv.conf` provided through `environment.etc` instead of resolvconf, the NixOS default. `services.resolved.enable = true` does that. The module configures that `environment.etc` entry, so the evaluation fails with resolvconf.
- A Claude account, or an account of another provider that the [gateway](gateway.md) supports.
- An SSH agent that holds your keys, if sessions are to use git over SSH. Without one, a session starts with `Warning: SSH_AUTH_SOCK is not a socket; the jail gets no SSH agent.`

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
            # claude.jail.knownHosts = [ "git.example.com ssh-ed25519 <host key>" ];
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
> Keep your user and its groups, such as `@wheel`, out of `nix.settings.trusted-users`. The jail reaches the Nix daemon as your user, so a session could otherwise make the daemon run a script as root, outside the jail. See [Persistence and host tools](security/host-tools.md#nix-daemon-gpu-and-graphify).

The jail trusts no SSH host key until you list it in [`claude.jail.knownHosts`](reference/home-manager.md#claudejailknownhosts). Git over SSH needs that. By default, listing a host also lets every session read, and send out, every repository your SSH agent's keys can read there, without a prompt. [`claude.jail.sshFetchMode = "prompt"`](reference/home-manager.md#claudejailsshfetchmode) asks for each login instead. See [Network and SSH](security/network-ssh.md#what-a-session-can-do-with-your-ssh-keys-without-asking).

### Add a known host

On the host, fetch the key of the server, here `git.example.com`, and print its fingerprint:

```sh
ssh-keyscan -q -t ed25519 git.example.com > hostkey
ssh-keygen -lf hostkey
cat hostkey
```

Compare the fingerprint with the one the server's operator publishes, since `ssh-keyscan` trusts whatever answers. If they match, put the line that `cat` prints into `claude.jail.knownHosts`, in place of the commented line above, and switch.

- The line must not be hashed, so do not pass `-H`. The jail's SSH agent filter and git relay skip hashed lines and `@cert-authority` lines, so a login to a host listed only that way is refused. If a host listed by a hashed line runs a server older than OpenSSH 8.9, a login as `git` asks you instead, without naming the host.
- The jail's SSH accepts only `ssh-ed25519` and `ssh-rsa` host keys. Use the Ed25519 key where the server has one: with `ssh-rsa` the jail asks for a SHA-1 signature, which OpenSSH servers refuse by default.
- For a port other than 22, add `-p <port>`. The line then names the host as `[host]:port`.

After your first session has started, test it with:

```sh
! git ls-remote git@git.example.com:owner/repo.git HEAD
```

Use a repository that your key can read. The command prints a commit id and `HEAD`.

## Existing Claude Code settings

Home Manager activation takes over the top-level keys of `~/.claude/settings.json` that the module or the profile sets, and replaces each of them as a whole. Keep a copy of the file before you switch, and put your own rules into [`claude.settings`](reference/home-manager.md#claudesettings).

With `homeModules.default`, these are only the keys you set in `claude.settings`, none by default.

With `homeModules.profile`, they are the keys you set there and these: `agentPushNotifEnabled`, `attribution`, `autoCompactWindow`, `autoMode`, `bashOutputMaxChars`, `effortLevel`, `enabledPlugins`, `env`, `extraKnownMarketplaces`, `hooks`, `idleCompaction`, `modelSettings`, `outputStyle`, `permissions`, `skipWorkflowUsageWarning`, `spinnerTipsEnabled`, `statusLine`, `subagentStatusLine`, `syncClaudeAiSkills`, `theme`, `timeFormat`.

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

`id -nG` lists `claude-net` and `claude-docker`, each service shows `active`, and `trusted-users` names neither your user nor one of your groups and is not `*`.

## Log in and start a session

1. Make sure that [`claude.projectsDir`](reference/home-manager.md#claudeprojectsdir), `~/Code` by default, exists, since the hourly unit of `agent-sweep`, which reclaims disk space, binds it. Create it, or set the option to the directory that holds your repositories.
2. Change into a repository below your home directory. A session cannot start in `claude.projectsDir` or in a directory above it.
3. Run `claude`.
4. Log in when Claude Code asks for it, or run `/login`. Open the URL it shows in your browser, and paste the code back into the session.

With the profile, sessions start in plan mode, also with an existing `~/.claude/settings.json`. [The profile](profile.md#change-or-switch-off-parts) says how to change that.

To sign in through the [gateway](gateway.md) instead, run `claude-gateway login` on the host and start the session with `CLAUDE_GATEWAY=1 claude`.

The session runs in a private tmux. F8 leaves it running and returns you to your shell, and `claude-attach` brings you back. When the session needs your approval, a host prompt appears in this terminal. [Sessions](sessions.md) explains the keys.

## Check the network

In the session, a leading `!` runs a command inside the jail.

```sh
! curl -sSI https://cache.nixos.org
! nix run nixpkgs#docker-client -- info
```

The first command prints a status line and headers, and the second prints the daemon's details under `Server:`. The jail has the docker daemon but the modules install no `docker` command, so the second line takes one from nixpkgs.

| Symptom | Cause and next step |
| --- | --- |
| The start fails with `Fatal: no default route in the jail after 10 s.` | The jail's network did not attach. Check that `id -nG` lists `claude-net`, then read `journalctl --user -t claude-jail-net` on the host. |
| The start fails with `refusing to launch from …` | The session's root is one that the jail does not accept. See [When a start is refused](sessions.md#when-a-start-is-refused). |
| The start fails with `Fatal: claude-egress is not active; …`, or the same for `claude-onlink` | Read `systemctl status claude-egress claude-onlink`. |
| `curl` fails | Run it on the host. If it works there, read `systemctl status claude-egress claude-onlink` and `journalctl --user -t claude-jail-net`. |
| `info` reports no permission on the socket | Your user manager does not have the group `claude-docker`. Check the groups and reboot. |
| `info` finds no daemon | Read `systemctl status claude-docker`. |
