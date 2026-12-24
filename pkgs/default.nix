# `net` is lib/net.nix applied to the claude.net values.
{
  pkgs,
  inputs,
  net,
  claude-tools ? (import ./rust.nix { inherit pkgs inputs; }).claude-tools,
}:
let
  inherit (pkgs) lib;
  hetzner = import ../lib/hetzner.nix;

  # The catalog embedded in CLIProxyAPI lags behind router-for-me/models and
  # -local-model only knows that one; bump this rev and hash to pick up new models.
  models = pkgs.fetchurl {
    url = "https://raw.githubusercontent.com/router-for-me/models/a918a02c18ad35b014a273d4b2d859d4aeaf08d7/models.json";
    hash = "sha256-n2AI0lNrv+DNJGQiVhyBAJi6HZite7xlHHRoYblj3cM=";
  };

  cliproxyapi = pkgs.buildGoModule rec {
    pname = "cliproxyapi";
    version = "7.3.16";
    src = pkgs.fetchFromGitHub {
      owner = "router-for-me";
      repo = "CLIProxyAPI";
      rev = "c404af96ebacedf8168b3c2bdbf4449a21cd1c1e";
      hash = "sha256-QS/Vf0Y0+tk4pANrCfwS957h6wrPMFIZ0nCqCPld95o=";
    };
    vendorHash = "sha256-r3yWkdMcM40G9jV7MxW/qNv3E9WrHavFilW24quEf+8=";
    # Callbacks bind to loopback; the updater and panel download are cut, so no setting enables them.
    # Keys with a base-url forward count_tokens, since that upstream counts its own models' tokens.
    postPatch = ''
      cp -- ${models} internal/registry/models/models.json
      substituteInPlace cmd/server/main.go \
        --replace-fail 'misc.StartAntigravityVersionUpdater(context.Background())' "" \
        --replace-fail 'managementasset.StartAutoUpdater(context.Background(), configFilePath)' ""
      substituteInPlace internal/api/server_management.go \
        --replace-fail 'managementasset.EnsureLatestManagementHTML(context.Background(), managementasset.StaticDir(s.configFilePath), cfg.ProxyURL, cfg.RemoteManagement.PanelGitHubRepository)' 'false'
      substituteInPlace internal/auth/claude/oauth_server.go \
        --replace-fail 'fmt.Sprintf(":%d", s.port)' 'fmt.Sprintf("127.0.0.1:%d", s.port)'
      substituteInPlace internal/api/handlers/management/auth_files_oauth_callback.go \
        --replace-fail 'fmt.Sprintf("0.0.0.0:%d", port)' 'fmt.Sprintf("127.0.0.1:%d", port)'
      substituteInPlace internal/runtime/executor/claude_executor_tokens.go \
        --replace-fail 'if shouldUseClaudeUpstreamTokenCount(apiKey, baseURL) {' \
          'if shouldUseClaudeUpstreamTokenCount(apiKey, baseURL) || auth.AuthKind() == cliproxyauth.AuthKindAPIKey && auth.Attributes["api_key"] != "" && auth.Attributes["base_url"] != "" {'
    '';
    buildPhase = ''
      go build -trimpath -buildvcs=false \
        -ldflags="-s -w -X main.Version=${version} -X main.Commit=${src.rev} -X main.BuildDate=1970-01-01T00:00:00Z" \
        -o cli-proxy-api ./cmd/server
    '';
    installPhase = ''
      install -Dm755 -- cli-proxy-api "$out/bin/cli-proxy-api"
    '';
  };

  gatewayScript = pkgs.writeShellApplication {
    name = "claude-gateway";
    runtimeInputs = [ pkgs.coreutils pkgs.curl pkgs.jq cliproxyapi ];
    runtimeEnv = {
      CLAUDE_GATEWAY_PORT = toString net.gatewayPort;
      CLAUDE_GATEWAY_HETZNER_URL = hetzner.baseUrl;
      CLAUDE_GATEWAY_HETZNER_MODELS = toString (builtins.attrNames hetzner.models);
    };
    text = builtins.readFile ../tools/gateway.sh;
  };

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

  claude-gateway = pkgs.runCommand "claude-gateway-checked" { nativeBuildInputs = [ pkgs.jq ]; } ''
    ${pkgs.bash}/bin/bash ${../tools/gateway.test.sh} ${../tools/gateway.sh}
    mkdir -p -- "$out/bin"
    ln -s -- ${lib.getExe gatewayScript} "$out/bin/"
  '';

  claude-gateway-wire = pkgs.runCommand "claude-gateway-wire-checked" {
    nativeBuildInputs = [ cliproxyapi pkgs.curl pkgs.jq pkgs.python3 ];
  } ''
    ${pkgs.bash}/bin/bash ${../tools/gateway-wire.test.sh} ${../tools/gateway.sh} ${../tools/fake-upstream.py}
    touch -- "$out"
  '';
} // import ./tmux.nix { inherit pkgs; }
