# The claude-tools workspace built with crane on the fenix stable toolchain; tests run at build time.
{ pkgs, inputs }:
let
  inherit (pkgs) lib;

  fenix = inputs.fenix.packages.${pkgs.stdenv.hostPlatform.system}.stable;
  craneLib = (inputs.crane.mkLib pkgs).overrideToolchain
    (fenix.withComponents [ "cargo" "rustc" "clippy" "rustfmt" ]);

  commonArgs = {
    pname = "claude-tools";
    inherit ((lib.importTOML ../Cargo.toml).workspace.package) version;
    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [
        ../Cargo.toml
        ../Cargo.lock
        ../clippy.toml
        ../tools/claude-tools
      ];
    };
    strictDeps = true;
  };
  cargoArtifacts = craneLib.buildDepsOnly commonArgs;
in {
  devToolchain = fenix.withComponents [ "cargo" "rustc" "clippy" "rustfmt" "rust-src" "rust-analyzer" ];

  claude-tools = craneLib.buildPackage (commonArgs // {
    inherit cargoArtifacts;
    nativeCheckInputs = [ pkgs.git pkgs.libgit2 pkgs.util-linux ];
  });

  claude-tools-clippy = craneLib.cargoClippy (commonArgs // {
    inherit cargoArtifacts;
    cargoClippyExtraArgs = "--all-targets -- -D warnings";
  });

  claude-tools-fmt = craneLib.cargoFmt commonArgs;
}
