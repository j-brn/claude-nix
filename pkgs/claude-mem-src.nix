# The claude-mem release that the plugin and the sync hub are both built from.
{ fetchFromGitHub }:
let
  version = "13.28.0";
in
{
  inherit version;
  src = fetchFromGitHub {
    owner = "thedotmack";
    repo = "claude-mem";
    tag = "v${version}";
    hash = "sha256-+8qVMzjXYTy3AwguFyKk3DsIN97hYtHHaoaqjKAYiVQ=";
  };
}
