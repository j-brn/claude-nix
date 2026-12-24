{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

    flake-parts = {
      url = "github:hercules-ci/flake-parts";
      inputs.nixpkgs-lib.follows = "nixpkgs";
    };

    crane.url = "github:ipetkov/crane";

    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [ "x86_64-linux" ];

      perSystem = { pkgs, lib, system, ... }:
        let
          rust = import ./pkgs/rust.nix { inherit inputs pkgs; };
          packages = import ./pkgs {
            inherit inputs pkgs;
            inherit (rust) claude-tools;
            net = import ./lib/net.nix { };
          };
        in {
          inherit packages;
          # The checked derivations run their tests at build time.
          checks = packages // {
            inherit (rust) claude-tools-clippy claude-tools-fmt;
          } // import ./checks.nix { inherit inputs pkgs lib system rust packages; };
          devShells.default = pkgs.mkShell {
            packages = [ rust.devToolchain pkgs.python3 pkgs.shellcheck pkgs.jq pkgs.libgit2 ];
            # Outside the tree, so a path: copy of the flake never carries build output.
            shellHook = ''
              export CARGO_TARGET_DIR="$HOME/.cache/claude-nix-target"
            '';
          };
        };
    };
}
