# claude-nix

A Nix flake that runs Claude Code inside a sandbox, the jail, on NixOS with Home Manager.
The jail is configured through `claude.*` options. [SECURITY.md](SECURITY.md) lists what it does not protect against.

## Flake outputs

- `homeModules.default`: the jailed `claude` and its host services.
- `homeModules.profile`: the same, plus instructions, agents, skills, hooks and settings.
- `nixosModules.default`: the egress filter and the rootless docker daemon.
- `packages`, `checks` and `devShells` for `x86_64-linux`.
- `lib.crane-cargo.x86_64-linux`: the build plan and compiled bases that the `crane-cargo` command reads.

The home module needs the NixOS module, which provides the egress filter.
Your user must be in the groups `claude-net` and `claude-docker`; without them the jail has no network and no docker. A user manager that keeps running, for example through linger, has the new groups only after it restarts.
Keep your user and its groups out of `nix.settings.trusted-users`, since the jail reaches the Nix daemon as your user.

## Commands

- `claude`: starts Claude Code in the jail.
- `claude-meta [<task> [<repo>...]]`: starts a task across several repositories; `--from <handoff>` plans from a handoff, `--list` lists tasks, `--clear` deletes finished ones (needs `claude.task.enable`, which the profile sets).
- `claude-attach <task> [<session>]`: attaches to a task's child session, or lists them (needs `claude.task.enable`).
- `claude-gateway login|key|usage`: signs the model gateway in to claude.ai, creates its client key without a login, or prints account limits.
- `agent-sweep [--dry-run] <dir>`: reclaims disk space from idle worktrees and unused cargo output under `<dir>`; a timer also runs it hourly on `claude.projectsDir`.
- `host-run '<command>'`: inside the jail, runs a command on the host after you approve it.
- `ssh`, `scp`, `sftp`, `rsync`: inside the jail, log in as any user to a host in `claude.jail.knownHosts`. You approve each login, and a hook asks the session for a reason in `CLAUDE_SSH_REASON`.
- `graphify`: queries a graph of the repository, which the profile builds in `graphify-out/` in the background at session start; git ignores it only where `programs.git.enable` is on.

## Launch variables

Set these in the shell that starts `claude`.

- `CLAUDE_PRESET`: `anthropic` (default) or `hetzner`, which runs the session on Hetzner Inference API models.
- `CLAUDE_GATEWAY`: `1` sends the `anthropic` preset through `claude-gateway`, which needs `claude-gateway login`; `0` does not, and unset follows `claude.gateway.default` (off by default).
- `CLAUDE_GPU`: `1` gives the jail the NVIDIA device nodes; the start fails when one is missing.
- `CLAUDE_SSH_AGENT`: `confirm`, `auto` or `off`; overrides `claude.jail.sshAgentMode`.
- `CLAUDE_SSH_FETCH`: `relay` or `prompt`; overrides `claude.jail.sshFetchMode`.
- `CLAUDE_HOST_EXEC`: `on` or `off`; overrides `claude.jail.hostExecMode`.
- `CLAUDE_PROMPT`: `terminal` or `dialog`; overrides `claude.jail.promptMode`.

Child sessions follow the `CLAUDE_PRESET`, `CLAUDE_GATEWAY`, `CLAUDE_GPU`, `CLAUDE_SSH_AGENT` (`confirm` becomes `auto`) and `CLAUDE_SSH_FETCH` of the `claude-meta` launch; a launch entry that names a preset overrides `CLAUDE_PRESET` for that session.

## Hetzner preset

In the NixOS configuration:

```nix
imports = [ inputs.claude-nix.nixosModules.default ];
claude.enable = true;
```

In the Home Manager configuration:

```nix
imports = [ inputs.claude-nix.homeModules.profile ];
claude.enable = true;
claude.hetzner.keyFile = "/run/agenix/hetzner-token";
```

The file holds the Hetzner API token. Keep it under `/run`, or under `$HOME` outside every path the jail binds. A sops-nix path works too; your user must own the secret.
After switching, create the gateway key on the host and start a session:

```sh
claude-gateway key
CLAUDE_PRESET=hetzner claude
```

Restart `claude-gateway` when the token changes.

## Layout

- `modules/`: the Home Manager and NixOS modules.
- `profile/`: instructions, agents, skills, hooks, settings and model routing.
- `pkgs/`: the package derivations.
- `lib/`: network defaults and the Hetzner model list.
- `tools/`: the Rust tools, shell scripts and tmux configurations.

## Development

```sh
nix develop
nix flake check
```

In the dev shell, `cargo` is the [crane-cargo](https://github.com/j-brn/crane-cargo) wrapper. `build`, `test`, `run`, `clippy` and its other supported commands go through Nix and refuse untracked files that the build may read; `--add-untracked`, placed directly after the command, registers them with `git add -N`. Calls the wrapper does not support run the real cargo. Pass `--release` to reuse the builds of `nix flake check`.
