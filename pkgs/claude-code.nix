# Claude Code from claude-nix's nixpkgs-small input, the default of claude.package.
{ pkgs, inputs }:
# legacyPackages has no allowUnfree, and claude-code is unfree.
(import inputs.nixpkgs-small {
  inherit (pkgs.stdenv.hostPlatform) system;
  config.allowUnfree = true;
}).claude-code
