# claude-mem's sync hub for self-hosting; main.ts stands in for the cmem.ai services it needs.
{ lib, stdenvNoCC, callPackage, fetchurl, makeWrapper, bun }:
let
  # Integrity from services/sync-api/bun.lock.
  postgres = fetchurl {
    url = "https://registry.npmjs.org/postgres/-/postgres-3.4.9.tgz";
    hash = "sha512-GD3qdB0x1z9xgFI6cdRD6xu2Sp2WCOEoe3mtnyB5Ee0XrrL5Pe+e4CCnJrRMnL1zYtRDZmQQVbvOttLnKDLnaw==";
  };
in
stdenvNoCC.mkDerivation {
  pname = "claude-mem-sync-hub";
  inherit (callPackage ../claude-mem-src.nix { }) version src;
  nativeBuildInputs = [ makeWrapper ];
  dontConfigure = true;
  dontBuild = true;

  # postgres.js ignores sslrootcert and passes no server name for an IP host, and Bun before 1.4 then checks the
  # certificate against localhost, so the check names the host itself.
  postPatch = ''
    substituteInPlace services/sync-api/src/index.ts --replace-fail \
      'const sql = postgres(env.DATABASE_URL, {' \
      'const tls = await import("node:tls");
      const sql = postgres(env.DATABASE_URL, {
        ssl: {
          ca: await Bun.file(process.env.DATABASE_CA_FILE!.trim()).text(),
          checkServerIdentity: (_, cert) => tls.checkServerIdentity(new URL(env.DATABASE_URL).hostname, cert),
        },'
  '';

  # Bun sends even loopback requests, and the token in them, through a proxy named in the environment.
  installPhase = ''
    runHook preInstall
    hub=$out/lib/claude-mem-sync-hub
    mkdir -p -- "$hub/node_modules/postgres"
    cp -r -- services/sync-api/src "$hub/src"
    cp -- ${./main.ts} "$hub/main.ts"
    tar -xzf ${postgres} --strip-components=1 -C "$hub/node_modules/postgres"
    makeWrapper ${lib.getExe bun} "$out/bin/claude-mem-sync-hub" \
      --set NODE_ENV production \
      --set no_proxy 127.0.0.1 \
      --unset NODE_TLS_REJECT_UNAUTHORIZED \
      --add-flags "run --no-install --no-env-file --config=/dev/null $hub/main.ts"
    runHook postInstall
  '';

  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    { "$out/bin/claude-mem-sync-hub" unknown 2>&1 || true; } | grep -F usage:
    { "$out/bin/claude-mem-sync-hub" 2>&1 || true; } | grep -F "DATABASE_URL is required"
    runHook postInstallCheck
  '';

  meta = {
    description = "Self-hosted hub for claude-mem's cloud sync";
    homepage = "https://github.com/thedotmack/claude-mem";
    license = lib.licenses.asl20;
    mainProgram = "claude-mem-sync-hub";
  };
}
