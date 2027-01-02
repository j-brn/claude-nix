# claude-nix

A Nix flake that runs Claude Code inside a sandbox, the jail, on NixOS with Home Manager. You configure the jail through `claude.*` options.

The documentation is at <https://j-brn.github.io/claude-nix/>:

- [Getting started](https://j-brn.github.io/claude-nix/getting-started.html): requirements, setup and the first session.
- [Security limits](https://j-brn.github.io/claude-nix/security/): what the jail does not protect against. Read it before you rely on the jail.

## Install

A short extract of [Getting started](https://j-brn.github.io/claude-nix/getting-started.html), which has the whole flake, the requirements and the steps after the switch. Add the input `claude-nix.url = "github:j-brn/claude-nix";`, pass `claude-nix` to your outputs, and add these modules to your NixOS system, which already imports the Home Manager module:

```nix
claude-nix.nixosModules.default
{
  claude.enable = true;
  services.resolved.enable = true;
  nix.settings.experimental-features = [ "nix-command" "flakes" ];
  nixpkgs.config.allowUnfreePredicate = pkg:
    builtins.elem (nixpkgs.lib.getName pkg) [ "claude-code" "intelephense" ];
  users.users.alice.extraGroups = [ "claude-net" "claude-docker" ];

  home-manager.useGlobalPkgs = true;
  home-manager.users.alice = {
    imports = [ claude-nix.homeModules.profile ];
    claude.enable = true;
  };
}
```

`homeModules.profile` adds one person's instructions, agents and settings; `homeModules.default` is the jail alone.

## Layout

- `modules/`: the Home Manager and NixOS modules.
- `profile/`: instructions, agents, skills, hooks, mods, settings and model routing.
- `pkgs/`: the package derivations, among them the build of the book.
- `lib/`: values the modules share: the network constants, the Hetzner models and their prices, the prompt timeout, the masked secret paths and the `tokenHashes` option of the services.
- `tools/`: the Rust tools, shell scripts and tmux configurations.
- `docs/`: the sources of the book.
- `dashboards/`: the Grafana dashboard.
- `.github/`: the workflow that publishes the book.
- `flake.nix`, `flake.lock` and `checks.nix`: the flake outputs, its locked inputs and its checks.
- `Cargo.toml`, `Cargo.lock` and `clippy.toml`: the Cargo workspace of the Rust tools.

## Development

```sh
nix develop
nix flake check
```

In the dev shell, `cargo` is the [crane-cargo](https://github.com/j-brn/crane-cargo) wrapper. `build`, `test`, `run`, `clippy` and its other supported commands go through Nix and refuse untracked files that the build may read; `--add-untracked`, placed directly after the command, registers them with `git add -N`. Calls the wrapper does not support run the real cargo. Pass `--release` to reuse the builds of `nix flake check`.

To build the book and open it:

```sh
nix build .#docs
xdg-open result/index.html
```
