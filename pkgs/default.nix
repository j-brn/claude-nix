# `net` is lib/net.nix applied to the claude.net values.
{
  pkgs,
  inputs,
  net,
  claude-tools ? (import ./rust.nix { inherit pkgs inputs; }).claude-tools,
  claude-code ? import ./claude-code.nix { inherit pkgs inputs; },
  promptTimeout ? (import ../lib/prompt-timeout.nix).default,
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

  agentSweepWorker = pkgs.writeShellApplication {
    name = "agent-sweep-worker";
    runtimeInputs = [
      pkgs.git
      pkgs.cargo
      pkgs.cargo-sweep
    ];
    text = ''
      exec ${claude-tools}/bin/agent-sweep-worker "$@"
    '';
  };

  # Only this scan sees host /proc; the worker runs repo-controlled git and cargo
  # code, so it gets its own PID namespace.
  agentSweep = pkgs.writeShellApplication {
    name = "agent-sweep";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.findutils
      pkgs.util-linux
    ];
    text = ''
      {
        rc=0
        find /proc/[0-9]*/cwd /proc/[0-9]*/fd -maxdepth 1 -type l -printf '%l\0' 2>/dev/null || rc=$?

        # find fails routinely on vanished or foreign pids; only a signal death means a cut-off scan.
        if ((rc < 128)); then
          printf 'agent-sweep: scan complete\0'
        fi
      } | unshare --user --map-current-user --pid --fork --kill-child --mount-proc \
        ${agentSweepWorker}/bin/agent-sweep-worker "$@"
    '';
  };

  configInstall = pkgs.writeShellApplication {
    name = "claude-config-install";
    runtimeInputs = [ pkgs.coreutils pkgs.jq ];
    text = builtins.readFile ../tools/config-install.sh;
  };

in {
  # The wrapper fixes the read-only policy: the server runs outside the jail with a GitLab token.
  gitlab-mcp = pkgs.buildNpmPackage {
    pname = "gitlab-mcp";
    version = "3.1.2";
    src = pkgs.fetchFromGitHub {
      owner = "zereight";
      repo = "gitlab-mcp";
      rev = "7e4e2bb025f241cdb551c5bb7d3458e00806f76a";
      hash = "sha256-N1x6G70khmJ0Mm4e+NGtzUySry9YcTtQAijgHJVKBvw=";
    };
    npmDepsHash = "sha256-+pRehKG/8KjIVtqroWiEs6djs/Ym2Qw/njM1u1/oO80=";
    npmFlags = [ "--ignore-scripts" ];
    postInstall = ''
      rm -- "$out/bin/zereight-mcp-gitlab"
      wrapProgram "$out/bin/mcp-gitlab" \
        --set STREAMABLE_HTTP true \
        --set HOST 127.0.0.1 \
        --set GITLAB_PERMISSION_MODE readonly \
        --set GITLAB_TOOLSETS core,pipelines \
        --set GITLAB_DISABLE_VERSION_CHECK true \
        --set MAX_REQUESTS_PER_MINUTE 600 \
        --set GITLAB_DENIED_TOOLS_REGEX '^(discover_tools|download_job_artifacts|get_pipeline_variables|get_pipeline_schedule|get_pipeline_schedule_variable)$' \
        --unset GITLAB_TOOLS \
        --unset GITLAB_PERSONAL_ACCESS_TOKEN \
        --unset GITLAB_GRAPHQL_URL \
        --unset GITLAB_ALLOWED_HOSTS \
        --unset GITLAB_USE_OAUTH \
        --unset GITLAB_OAUTH_TOKEN_SCRIPT \
        --unset GITLAB_MCP_OAUTH \
        --unset REMOTE_AUTHORIZATION \
        --unset GITLAB_AUTH_COOKIE_PATH \
        --unset NODE_TLS_REJECT_UNAUTHORIZED \
        --unset NODE_OPTIONS
    '';
    doInstallCheck = true;
    nativeInstallCheckInputs = [ pkgs.curl pkgs.jq ];
    installCheckPhase = ''
      runHook preInstallCheck
      ${pkgs.bash}/bin/bash ${../tools/gitlab-mcp.test.sh} "$out/bin/mcp-gitlab" ${../tools/gitlab-mcp-tools.txt}
      runHook postInstallCheck
    '';
    meta = {
      description = "GitLab MCP server, wrapped with a read-only tool policy";
      homepage = "https://github.com/zereight/gitlab-mcp";
      license = lib.licenses.mit;
      mainProgram = "mcp-gitlab";
    };
  };

  inherit claude-tools;

  # Its own derivation, so the jail's PATH entry offers host-run and not the broker.
  host-run = pkgs.runCommand "host-run" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/host-run "$out/bin/host-run"
  '';

  # Its own derivation, so the meta orchestrator's PATH entry offers task-launch and task-status and not the launcher.
  task-launch = pkgs.runCommand "task-launch" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/task-launch "$out/bin/task-launch"
    ln -s -- ${claude-tools}/bin/task-status "$out/bin/task-status"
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

  claude-config-install = pkgs.runCommand "claude-config-install-checked" { nativeBuildInputs = [ pkgs.jq ]; } ''
    ${pkgs.bash}/bin/bash ${../tools/config-install.test.sh} ${lib.getExe configInstall}
    mkdir -p -- "$out/bin"
    ln -s -- ${lib.getExe configInstall} "$out/bin/"
  '';

  agent-sweep = pkgs.runCommand "agent-sweep" {
    nativeBuildInputs = [ pkgs.git pkgs.util-linux ];
  } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${agentSweep}/bin/agent-sweep "$out/bin/agent-sweep"
    ${pkgs.bash}/bin/bash ${../tools/agent-sweep.test.sh} ${agentSweep}/bin/agent-sweep
  '';
} // import ./tmux.nix { inherit pkgs; }
// import ./review.nix { inherit pkgs inputs claude-tools; }
