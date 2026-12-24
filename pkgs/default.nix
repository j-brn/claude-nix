{
  pkgs,
  inputs,
  claude-tools ? (import ./rust.nix { inherit pkgs inputs; }).claude-tools,
}:
let
  inherit (pkgs) lib;

in {
  inherit claude-tools;
}
