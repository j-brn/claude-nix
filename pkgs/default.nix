{
  pkgs,
  inputs,
  claude-tools ? (import ./rust.nix { inherit pkgs inputs; }).claude-tools,
}:
let
  inherit (pkgs) lib;

in {
  inherit claude-tools;

  # Its own derivation, so the jail's PATH entry offers host-run and not the broker.
  host-run = pkgs.runCommand "host-run" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/host-run "$out/bin/host-run"
  '';

  # The jail's GIT_SSH_COMMAND, the client of ssh-filter's read relay.
  claude-git-ssh = pkgs.runCommand "claude-git-ssh" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/claude-git-ssh "$out/bin/claude-git-ssh"
  '';
} // import ./tmux.nix { inherit pkgs; }
