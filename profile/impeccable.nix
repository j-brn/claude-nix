# The Impeccable design engine that the impeccable skill's launcher and hooks run.
{ inputs, pkgs }:
pkgs.rustPlatform.buildRustPackage {
  pname = "impeccable";
  version = (pkgs.lib.importTOML "${inputs.impeccable}/Cargo.toml").workspace.package.version;
  src = inputs.impeccable;
  cargoLock.lockFile = "${inputs.impeccable}/Cargo.lock";
  cargoBuildFlags = [ "-p" "impeccable" ];
  # The tests drive a real browser and reach the network.
  doCheck = false;
  meta.mainProgram = "impeccable";
}
