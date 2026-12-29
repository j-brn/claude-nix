{ pkgs, inputs, claude-tools, review ? null }:
let
  inherit (pkgs) lib;

  reviewScript = source: builtins.readFile ../tools/review-container.sh + builtins.readFile source;

  # Lets the helpers register a review at the tunnel. An empty REVIEW_HOST turns the relay off, whatever the session's environment holds.
  relayEnv = if review == null then { REVIEW_HOST = ""; } else {
    REVIEW_HOST = lib.removePrefix "https://" review.url;
    REVIEW_PORT = toString review.port;
    REVIEW_LOCAL_ONLY = lib.concatLines review.localOnly;
  };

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
    # Behind the relay the page is served below a path, so its URLs must be relative. Tailwind
    # would take class names with absolute URLs from the demo data.
    postPatch = ''
      substituteInPlace src/utils/diffMode.ts \
        --replace-fail "DEFAULT_DIFF_VIEW_MODE: DiffViewMode = 'split'" "DEFAULT_DIFF_VIEW_MODE: DiffViewMode = 'unified'"
      substituteInPlace vite.config.ts \
        --replace-fail "root: 'src/client'," "root: 'src/client', base: './',"
      rm -r public/site-data
      find src/client -name '*.ts*' ! -name '*.test.*' -exec sed -i -E "s#(['\"\`])/api/#\1api/#g" {} +
    '';
    installPhase = ''
      runHook preInstall
      status=0
      grep -rnoE "([\"'\`]|url\()/([A-Za-z0-9_-]+[/.]|api\b).{0,40}" dist/client || status=$?

      if [ "$status" -ne 1 ]; then
        echo "difit's client bundle has absolute URLs or could not be searched" >&2
        exit 1
      fi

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
    } // relayEnv;
    text = reviewScript ../tools/human-review.sh;
  };

  humanReview = pkgs.runCommand "human-review-checked" { nativeBuildInputs = [ pkgs.git pkgs.jq ]; passthru.script = humanReviewScript; } ''
    ${pkgs.bash}/bin/bash ${../tools/human-review.test.sh} ${pkgs.writeText "human-review.sh" (reviewScript ../tools/human-review.sh)}
    mkdir -p -- "$out/bin"
    ln -s -- ${lib.getExe humanReviewScript} "$out/bin/"
  '';

  # Copied out of claude-tools, so the image does not carry the other tools.
  designReviewServer = pkgs.runCommand "design-review-server" { } ''
    install -D -m 755 -- ${claude-tools}/bin/design-review-server "$out/bin/design-review-server"
  '';

  # /data is in the image for the helper's docker cp; incoming is not, because overlayfs cannot rename a directory from an image layer.
  designReviewImage = pkgs.dockerTools.streamLayeredImage {
    name = "design-review";
    extraCommands = "mkdir data";
    config = {
      Entrypoint = [ "${designReviewServer}/bin/design-review-server" ];
      Env = [ "DR_PORT=4967" "PATH=${designReviewServer}/bin" ];
      ExposedPorts."4967/tcp" = { };
    };
  };

  designReviewScript = pkgs.writeShellApplication {
    name = "design-review";
    runtimeInputs = [ pkgs.docker-client pkgs.git pkgs.jq pkgs.coreutils pkgs.curl ];
    runtimeEnv = {
      DESIGN_REVIEW_IMAGE_STREAM = "${designReviewImage}";
      DESIGN_REVIEW_IMAGE = "${designReviewImage.imageName}:${designReviewImage.imageTag}";
    } // relayEnv // lib.optionalAttrs (review != null) { REVIEW_FRAME_HOST = lib.removePrefix "https://" review.frameUrl; };
    text = reviewScript ../tools/design-review.sh;
  };

  designReview = pkgs.runCommand "design-review-checked" { nativeBuildInputs = [ pkgs.git pkgs.jq ]; passthru.script = designReviewScript; } ''
    ${pkgs.bash}/bin/bash ${../tools/design-review.test.sh} ${pkgs.writeText "design-review.sh" (reviewScript ../tools/design-review.sh)}
    mkdir -p -- "$out/bin"
    ln -s -- ${lib.getExe designReviewScript} "$out/bin/"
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

  design-review-image = designReviewImage;

  design-review = designReview;

  design-review-skill = pkgs.runCommand "design-review-skill" { } ''
    mkdir -- "$out"
    substitute ${../profile/skills/design-review/SKILL.md} "$out/SKILL.md" \
      --replace-fail "@designReview@" "${designReview}/bin/design-review"
  '';
}
