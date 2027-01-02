# Introduction

claude-nix is a Nix flake that runs Claude Code inside a sandbox, the jail, on NixOS with Home Manager. You configure the jail through `claude.*` options.

## What a session can reach

A session can write the repository it starts in and a few directories of your home directory, such as `~/.cache` and `~/.claude`. It reaches the internet through a filtered network and runs containers on a rootless docker daemon that all sessions share, separate from the host's.

It cannot reach host loopback apart from a few forwarded ports, or your LAN. By default it reads over SSH from the hosts in `claude.jail.knownHosts` without a prompt, through the git relay, which runs on the host and so also reaches listed hosts in your LAN or VPN, see [what a session can do with your SSH keys without asking](security/network-ssh.md#what-a-session-can-do-with-your-ssh-keys-without-asking). For other SSH logins and for commands on the host it asks you in a host prompt, a question that a program outside the jail shows in your terminal, unless it is a push or command you approved ahead.

The jail does not protect against everything. Read [Security limits](security/index.md) before you rely on it.

## Flake outputs

| Output | What it is |
| --- | --- |
| `homeModules.default` | The jailed `claude` and its host services. |
| `homeModules.profile` | The same, plus agents, skills, hooks, instructions and settings. See [The profile](profile.md). |
| `nixosModules.default` | The egress filter and the rootless docker daemon. |
| `nixosModules.usage-hub` | The [usage service](usage-service.md). |
| `nixosModules.review-relay` | The [review relay](review-relay.md). |
| `packages`, `checks`, `devShells` | For `x86_64-linux`. |
| `lib.crane-cargo.x86_64-linux` | The build plan and compiled bases that the `crane-cargo` command reads. |

The package `claude-usage-dashboard` is the Grafana dashboard of the [usage service](usage-service.md).

`nixosModules.usage-hub` and `nixosModules.review-relay` do not need `claude.enable`. Each sets the `package` option of its service to this flake's `claude-usage-hub` or `claude-review-relay`.

[Getting started](getting-started.md) sets up the home and NixOS modules.
