# The claude-tools workspace built with crane-cargo on the fenix stable toolchain.
{ pkgs, inputs }:
let
  inherit (pkgs) lib;

  fenix = inputs.fenix.packages.${pkgs.stdenv.hostPlatform.system}.stable;
  moldStdenv = p: p.stdenvAdapters.useMoldLinker p.stdenv;
  craneLib = ((inputs.crane.mkLib pkgs).overrideScope (_: _: {
    stdenvSelector = moldStdenv;
  })).overrideToolchain (fenix.withComponents [ "cargo" "rustc" "clippy" "rustfmt" ]);

  workspace = inputs.crane-cargo.lib.mkRustWorkspace {
    inherit craneLib;
    checkProfile = "release";
    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions [
        ../Cargo.toml
        ../Cargo.lock
        ../clippy.toml
        ../tools/claude-tools
      ];
    };
    commonArgs = {
      pname = "claude-tools";
      inherit ((lib.importTOML ../Cargo.toml).workspace.package) version;
      strictDeps = true;
    };
    checkArgs.nativeCheckInputs = [ pkgs.git pkgs.libgit2 pkgs.tmux pkgs.util-linux ];
  };
in {
  inherit workspace;

  stdenv = moldStdenv pkgs;

  devToolchain = fenix.withComponents [ "cargo" "rustc" "clippy" "rustfmt" "rust-src" "rust-analyzer" ];

  # The test runs are inputs of the package, so it only builds when they pass.
  claude-tools = workspace.checks.package.overrideAttrs {
    testRuns = [ workspace.checks.nextest workspace.checks.doctest ];
  };

  claude-tools-clippy = workspace.checks.clippy;
  claude-tools-fmt = workspace.checks.fmt;
}
