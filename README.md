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
- `claude-attach [<word>]`, `claude-attach <task> <session>`: lists the running sessions, also over SSH, and attaches to the number you enter. `<word>`, the start of a repository or task name, or a task id or socket pid, narrows the list, and a single match attaches at once. `prompt` marks a session where a host prompt waits; `working` and `idle` are guesses.
- `claude-gateway login [claude|codex|antigravity|kimi|kimi-ai|xai]`: signs the model gateway in to a provider, `claude` by default.
- `claude-gateway usage`: prints account limits and the usage resets of Claude accounts.
- `claude-gateway reset <account> [<grant>]`: uses up one usage reset for good, after you confirm it in a terminal. `<account>` is the account name `usage` shows, or an email that only one account has.
- `claude-gateway key`: creates the gateway's client key without a login.
- `agent-sweep [--dry-run] <dir>`: reclaims disk space from idle worktrees and unused cargo output under `<dir>`; a timer also runs it hourly on `claude.projectsDir`.
- `host-run --reason '<what it does and what for>' '<command>'`: inside the jail, runs a command on the host after you approve it; the reason is 10 to 120 printable ASCII characters.
- `ssh`, `scp`, `sftp`, `rsync`: inside the jail, log in as any user to a host in `claude.jail.knownHosts`. You approve each login, and a hook asks the session for a reason in `CLAUDE_SSH_REASON`.
- `graphify`: queries a graph of the repository, which the profile builds in `graphify-out/` in the background at session start; git ignores it only where `programs.git.enable` is on.

## Sessions

A `claude` or `claude-meta` started in a terminal runs in a private tmux.

- F8, a closed window or a lost connection leaves the session running, with Claude and its host services, until Claude exits. This includes a `claude-meta` still at its first question. To survive an SSH logout, logind's `KillUserProcesses` must be off, as it is by default on NixOS; linger alone is not enough.
- F9 opens a host shell, which is not jailed, below Claude, and then switches between the two; `exit` closes it, and so does the end of Claude. It starts in the launch directory with your shell configuration, so opening it can already run code the jail left there ([SECURITY.md](SECURITY.md)). If that directory was moved or replaced by a symlink, the shell starts in your home directory and says so. Under 100 columns one of them fills the window. A click selects a pane.
- In `claude-meta`, F10 shows or hides the task panel, F12 steps through the child sessions and F11 returns. F9 in a child's view opens that child's shell.
- A host prompt shows in an attached terminal and moves to the one that attached last. With none attached it waits, within `claude.jail.promptTimeout`.

With `CLAUDE_PROMPT=dialog` or `claude.jail.promptMode = "dialog"`, or when stdin, stdout or stderr is not a terminal, a `claude` or `claude-meta` gets no tmux of its own: it ends with its terminal, is not listed and has no F8 or F9. Child sessions always run in the task's tmux.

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
