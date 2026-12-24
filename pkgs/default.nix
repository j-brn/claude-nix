{
  pkgs,
  inputs,
  claude-tools ? (import ./rust.nix { inherit pkgs inputs; }).claude-tools,
}:
let
  inherit (pkgs) lib;

in {
  inherit claude-tools;

  # The jail's GIT_SSH_COMMAND, the client of ssh-filter's read relay.
  claude-git-ssh = pkgs.runCommand "claude-git-ssh" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/claude-git-ssh "$out/bin/claude-git-ssh"
  '';
}
