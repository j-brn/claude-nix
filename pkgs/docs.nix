# The mdBook in docs/, with the option reference rendered from the modules and every internal link checked.
{ inputs, pkgs, system }:
let
  home = inputs.home-manager.lib.homeManagerConfiguration {
    inherit pkgs;
    modules = [
      inputs.self.homeModules.default
      {
        home = {
          username = "alice";
          homeDirectory = "/home/alice";
          stateVersion = "26.05";
          enableNixpkgsReleaseCheck = false;
        };
      }
    ];
  };

  nixos = inputs.nixpkgs.lib.nixosSystem {
    modules = [
      inputs.self.nixosModules.default
      inputs.self.nixosModules.usage-hub
      inputs.self.nixosModules.review-relay
      { nixpkgs.hostPlatform = system; }
    ];
  };

  reference = options: (pkgs.nixosOptionsDoc {
    inherit options;
    transformOptions = option: option // { declarations = [ ]; };
  }).optionsCommonMark;

  homeReference = reference { inherit (home.options) claude; };
  nixosReference = reference {
    inherit (nixos.options) claude;
    services = { inherit (nixos.options.services) claude-usage-hub claude-review-relay; };
  };
in
pkgs.runCommand "claude-nix-docs" { nativeBuildInputs = [ pkgs.mdbook pkgs.lychee pkgs.cacert ]; } ''
  cp -r --no-preserve=mode ${../docs} docs
  cat ${homeReference} >> docs/src/reference/home-manager.md
  cat ${nixosReference} >> docs/src/reference/nixos.md
  mdbook build docs --dest-dir "$out"
  lychee --no-progress --offline --include-fragments --root-dir "$out" --exclude-path '/(404|print)\.html$' "$out"
''
