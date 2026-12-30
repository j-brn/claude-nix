# Introduction

claude-nix is a Nix flake that runs Claude Code inside a sandbox, the jail, on NixOS with Home Manager. You configure the jail through `claude.*` options.

## What a session can reach

A session can write the repository it starts in and a few directories of your home directory, such as `~/.cache` and `~/.claude`. It reaches the internet through a filtered network and runs containers on a rootless docker daemon that all sessions share, separate from the host's.

It cannot reach host loopback apart from a few forwarded ports, or your LAN. By default it reads over SSH from the hosts in `claude.jail.knownHosts` without a prompt, through a relay that runs on the host and so also reaches listed hosts in your LAN or VPN, see [Network and SSH](security/network-ssh.md). For other SSH logins and for commands on the host it asks you in a host prompt, unless you approved them ahead.

The jail does not protect against everything. Read [Security limits](security/index.md) before you rely on it.

## Flake outputs

| Output | What it is |
| --- | --- |
| `homeModules.default` | The jailed `claude` and its host services. |
| `homeModules.profile` | The same, plus instructions, agents, skills, hooks and settings. See [The profile](profile.md). |
| `nixosModules.default` | The egress filter and the rootless docker daemon. |
| `nixosModules.usage-hub` | The [usage service](usage-service.md), `services.claude-usage-hub`. |
| `nixosModules.review-relay` | The [review relay](review-relay.md), `services.claude-review-relay`. |
| `packages`, `checks`, `devShells` | For `x86_64-linux`. The package `claude-usage-dashboard` is the Grafana dashboard of the [usage service](usage-service.md). |
| `lib.crane-cargo.x86_64-linux` | The build plan and compiled bases that the `crane-cargo` command reads. |

`nixosModules.usage-hub` and `nixosModules.review-relay` do not need `claude.enable`. Each sets the `package` option of its service to this flake's `claude-usage-hub` or `claude-review-relay`.

[Getting started](getting-started.md) sets up the home and NixOS modules.
