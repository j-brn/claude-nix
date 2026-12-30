{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    nixpkgs-small.url = "github:NixOS/nixpkgs/nixos-unstable-small";

    flake-parts = {
      url = "github:hercules-ci/flake-parts";
      inputs.nixpkgs-lib.follows = "nixpkgs";
    };

    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    crane.url = "github:ipetkov/crane";

    crane-cargo = {
      url = "github:j-brn/crane-cargo";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.crane.follows = "crane";
    };

    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    mattpocock-skills = {
      url = "github:mattpocock/skills";
      flake = false;
    };

    humanizer = {
      url = "github:blader/humanizer";
      flake = false;
    };

    ponytail = {
      url = "github:DietrichGebert/ponytail";
      flake = false;
    };

    caveman = {
      url = "github:JuliusBrussee/caveman";
      flake = false;
    };

    i-have-adhd = {
      url = "github:ayghri/i-have-adhd";
      flake = false;
    };

    impeccable = {
      url = "github:pbakaus/impeccable";
      flake = false;
    };

    vercel-agent-skills = {
      url = "github:vercel-labs/agent-skills";
      flake = false;
    };

    web-interface-guidelines = {
      url = "github:vercel-labs/web-interface-guidelines";
      flake = false;
    };

    difit = {
      url = "github:yoshiko-pg/difit/v5.0.12";
      flake = false;
    };

    claude-plugins-official = {
      url = "github:anthropics/claude-plugins-official";
      flake = false;
    };
  };

  outputs = inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } ({ config, lib, withSystem, ... }: {
      systems = [ "x86_64-linux" ];

      perSystem = { pkgs, lib, system, ... }:
        let
          rust = import ./pkgs/rust.nix { inherit inputs pkgs; };
          packages = import ./pkgs {
            inherit inputs pkgs;
            inherit (rust) claude-tools;
            net = import ./lib/net.nix { };
          } // {
            docs = import ./pkgs/docs.nix { inherit inputs pkgs system; };
          };
        in {
          _module.args = { inherit rust; };
          inherit packages;
          # A package with tests builds only when they pass.
          checks = packages // {
            inherit (rust) claude-tools-clippy claude-tools-fmt;
          } // import ./checks.nix { inherit inputs pkgs lib system rust packages; };
          devShells.default = pkgs.mkShell.override { inherit (rust) stdenv; } {
            # The cargo wrapper comes first, so it hides the cargo of the toolchain.
            packages = [ rust.workspace.cli rust.workspace.cargo rust.devToolchain pkgs.python3 pkgs.shellcheck pkgs.jq pkgs.libgit2 pkgs.tmux pkgs.util-linux ];
            # Outside the tree, so a path: copy of the flake never carries build output.
            shellHook = ''
              export CARGO_TARGET_DIR="$HOME/.cache/claude-nix-target"
            '';
          };
        };

      flake =
        let
          # Modules get this flake's inputs through the closure, because consumers bind
          # their own `inputs` in specialArgs.
          home = {
            key = "claude-nix/home";
            imports = [ (import ./modules/home { inherit inputs; }) ];
          };
        in {
          # The crane-cargo command reads the plan and the bases from this output.
          lib.crane-cargo = lib.genAttrs config.systems (system: withSystem system ({ rust, ... }: {
            inherit (rust.workspace) plan bases;
          }));
          homeModules.default = home;
          homeModules.profile = {
            key = "claude-nix/profile";
            imports = [ home (import ./profile { inherit inputs; }) ];
          };
          nixosModules.default = ./modules/nixos;
          nixosModules.usage-hub = {
            key = "claude-nix/usage-hub";
            imports = [ ./modules/nixos/usage-hub.nix ({ pkgs, lib, ... }: {
              services.claude-usage-hub.package = lib.mkDefault
                (withSystem pkgs.stdenv.hostPlatform.system ({ config, ... }: config.packages.claude-usage-hub));
            }) ];
          };
          nixosModules.review-relay = {
            key = "claude-nix/review-relay";
            imports = [ ./modules/nixos/review-relay.nix ({ pkgs, lib, ... }: {
              services.claude-review-relay.package = lib.mkDefault
                (withSystem pkgs.stdenv.hostPlatform.system ({ config, ... }: config.packages.claude-review-relay));
            }) ];
          };
        };
    });
}
