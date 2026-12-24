{ pkgs, inputs, claude-tools }:
let
  inherit (pkgs) lib;

  reviewScript = source: builtins.readFile ../tools/review-container.sh + builtins.readFile source;

  humanReviewDifit = pkgs.stdenvNoCC.mkDerivation (finalAttrs: {
    pname = "difit";
    inherit (lib.importJSON "${finalAttrs.src}/package.json") version;
    src = inputs.difit;
    pnpmWorkspaces = [ "difit" ];
    pnpmDeps = pkgs.fetchPnpmDeps {
      inherit (finalAttrs) pname version src pnpmWorkspaces;
      pnpm = pkgs.pnpm_11;
      fetcherVersion = 5;
      hash = "sha256-cZEd/JRj0ypSklQtfiz1UQh+WDHsIg/aTKnkE3YYzC4=";
    };
    nativeBuildInputs = [ pkgs.nodejs-slim pkgs.pnpm_11 pkgs.pnpmConfigHook pkgs.pnpmBuildHook pkgs.nukeReferences ];
    # The human review reads better in one column; difit has no flag for its default view.
    postPatch = ''
      substituteInPlace src/utils/diffMode.ts \
        --replace-fail "DEFAULT_DIFF_VIEW_MODE: DiffViewMode = 'split'" "DEFAULT_DIFF_VIEW_MODE: DiffViewMode = 'unified'"
    '';
    installPhase = ''
      runHook preInstall
      rm -rf node_modules
      pnpm install --offline --prod --ignore-scripts --frozen-lockfile --filter difit
      mkdir -p "$out/lib/node_modules/difit"
      cp -r dist package.json node_modules "$out/lib/node_modules/difit/"
      runHook postInstall
    '';
    # Patched shebangs would pull bash and nodejs into the image; difit is started through node.
    postFixup = ''find "$out" -type f -exec nuke-refs {} +'';
    allowedReferences = [ ];
  });

  # Copied out of claude-tools, so the image does not carry the other tools.
  humanReviewProxy = pkgs.runCommand "human-review-proxy" { } ''
    install -D -m 755 -- ${claude-tools}/bin/human-review-proxy "$out/bin/human-review-proxy"
  '';

  humanReviewImage = pkgs.dockerTools.streamLayeredImage {
    name = "human-review";
    extraCommands = "mkdir -m 1777 tmp";
    config = {
      Entrypoint = [
        "${humanReviewProxy}/bin/human-review-proxy"
        (lib.getExe pkgs.nodejs-slim)
        "${humanReviewDifit}/lib/node_modules/difit/dist/cli/index.js"
      ];
      Env = [ "HOME=/tmp" ];
      ExposedPorts."4966/tcp" = { };
    };
  };

  humanReviewScript = pkgs.writeShellApplication {
    name = "human-review";
    runtimeInputs = [ pkgs.docker-client pkgs.git pkgs.jq pkgs.coreutils pkgs.curl ];
    runtimeEnv = {
      HUMAN_REVIEW_IMAGE_STREAM = "${humanReviewImage}";
      HUMAN_REVIEW_IMAGE = "${humanReviewImage.imageName}:${humanReviewImage.imageTag}";
    };
    text = reviewScript ../tools/human-review.sh;
  };

  humanReview = pkgs.runCommand "human-review-checked" { nativeBuildInputs = [ pkgs.git pkgs.jq ]; } ''
    ${pkgs.bash}/bin/bash ${../tools/human-review.test.sh} ${pkgs.writeText "human-review.sh" (reviewScript ../tools/human-review.sh)}
    mkdir -p -- "$out/bin"
    ln -s -- ${lib.getExe humanReviewScript} "$out/bin/"
  '';
in {
  human-review-difit = humanReviewDifit;

  human-review-image = humanReviewImage;

  human-review = humanReview;

  human-review-skill = pkgs.runCommand "human-review-skill" { } ''
    mkdir -- "$out"
    substitute ${../profile/skills/human-review/SKILL.md} "$out/SKILL.md" \
      --replace-fail "@humanReview@" "${humanReview}/bin/human-review"
  '';
}
