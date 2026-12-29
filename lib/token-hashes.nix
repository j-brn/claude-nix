# The `tokenHashes` option of the services that machines reach with a token each, and its assertions.
{ lib }:
{
  option = lib.mkOption {
    type = lib.types.attrsOf (lib.types.strMatching "[0-9a-f]{64}");
    example = { laptop = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"; };
    description = ''
      SHA-256 of each machine's token in lowercase hex, by machine name. A name is up to 32 characters
      of `a-z`, `0-9` and `-`, and not `limits`. A token must be random and have at least 128 bits,
      since its hash is readable in the Nix store.
    '';
  };

  # `path` is the option's full name.
  assertions = path: tokenHashes: [
    {
      assertion = tokenHashes != { };
      message = "${path} needs at least one machine.";
    }
    {
      assertion = lib.allUnique (builtins.attrValues tokenHashes);
      message = "${path}: two machines have the same hash.";
    }
  ] ++ map (machine: {
    assertion = builtins.match "[a-z0-9-]{1,32}" machine != null && machine != "limits";
    message = "${path}: the machine name '${machine}' must match [a-z0-9-]{1,32} and not be 'limits'.";
  }) (builtins.attrNames tokenHashes);

  arguments = lib.mapAttrsToList (machine: hash: "--token-hash=${machine}=${hash}");
}
