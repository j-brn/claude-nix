# `net` is lib/net.nix applied to the claude.net values.
{
  pkgs,
  inputs,
  net,
  claude-tools ? (import ./rust.nix { inherit pkgs inputs; }).claude-tools,
  # The CLI claude-mem's observer runs, and the version claude-gateway names to Claude; the profile passes claude.package, whose default this is.
  claude-code ? import ./claude-code.nix { inherit pkgs inputs; },
  # The orchestrator prompt names it; the module passes claude.jail.promptTimeout, whose default this is.
  promptTimeout ? (import ../lib/prompt-timeout.nix).default,
  # { port, dataDir, excludeProjects } lets claude-mem sync through the proxy on that loopback port.
  memSync ? null,
  # { url, frameUrl, port, localOnly } lets the review helpers register at the review tunnel on that loopback port.
  review ? null,
}:
let
  inherit (pkgs) lib;
  hetzner = import ../lib/hetzner.nix;

  scriptWith = runtimeEnv: tools: name: source: pkgs.writeShellApplication {
    inherit name runtimeEnv;
    runtimeInputs = [ pkgs.jq pkgs.coreutils pkgs.findutils pkgs.gnused pkgs.gnugrep pkgs.util-linux ] ++ tools;
    text = builtins.readFile ../profile/hooks/prelude.sh + builtins.readFile source;
  };

  # graphify re-execs `python argv[0]` to pin the hash seed, and on Nix argv[0] is the bash wrapper, so preset the seed.
  # Its `python -c` workers would import modules planted in the repository they start in, hence the safe path and no PYTHONPATH.
  graphify = pkgs.graphify.overridePythonAttrs (old: {
    makeWrapperArgs = (old.makeWrapperArgs or [ ]) ++ [ "--set-default" "PYTHONHASHSEED" "0" "--set" "PYTHONSAFEPATH" "1" "--unset" "PYTHONPATH" ];
  });

  orchestrator = pkgs.replaceVars ../profile/orchestrator.md {
    promptTimeout = toString promptTimeout;
    callTimeout = (import ../lib/prompt-timeout.nix).callTimeout promptTimeout;
  };

  claudeMemWith = sync: import ../profile/claude-mem.nix { inherit pkgs sync; inherit (net) gatewayPort; claude = claude-code; };
  claudeMem = claudeMemWith memSync;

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
    # Without cgo the binary has no plugin loader.
    env.CGO_ENABLED = 0;
    # Callbacks bind to loopback; the updater and panel download are cut, so no setting enables them.
    # Keys with a base-url forward count_tokens, since that upstream counts its own models' tokens.
    postPatch = ''
      cp -- ${models} internal/registry/models/models.json
      cp -- ${./cliproxyapi/text_only_models.go} internal/runtime/executor/text_only_models.go
      cp -- ${./cliproxyapi/gateway_local.go} sdk/cliproxy/gateway_local.go
      substituteInPlace sdk/cliproxy/service_lifecycle.go \
        --replace-fail 'usage.StartDefault(ctx)' 'startGatewayLocal(ctx, s.coreManager); usage.StartDefault(ctx)'
      substituteInPlace internal/runtime/executor/claude_executor.go \
        --replace-fail 'return sanitizeClaudeWebSearchDomains(sanitized)' 'return replaceUnreadableBlocks(sanitizeClaudeWebSearchDomains(sanitized), baseModel)'
      substituteInPlace cmd/server/main.go \
        --replace-fail 'misc.StartAntigravityVersionUpdater(context.Background())' "" \
        --replace-fail 'managementasset.StartAutoUpdater(context.Background(), configFilePath)' ""
      substituteInPlace internal/api/server_management.go \
        --replace-fail 'managementasset.EnsureLatestManagementHTML(context.Background(), managementasset.StaticDir(s.configFilePath), cfg.ProxyURL, cfg.RemoteManagement.PanelGitHubRepository)' 'false'
      substituteInPlace internal/auth/claude/oauth_server.go \
        --replace-fail 'fmt.Sprintf(":%d", s.port)' 'fmt.Sprintf("127.0.0.1:%d", s.port)'
      substituteInPlace internal/auth/codex/oauth_server.go \
        --replace-fail 'fmt.Sprintf(":%d", s.port)' 'fmt.Sprintf("127.0.0.1:%d", s.port)'
      substituteInPlace sdk/auth/antigravity.go \
        --replace-fail 'fmt.Sprintf(":%d", port)' 'fmt.Sprintf("127.0.0.1:%d", port)'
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
      grep -qF 'plugin loading requires cgo' cli-proxy-api || { echo "cli-proxy-api can load plugins" >&2; exit 1; }
      install -Dm755 -- cli-proxy-api "$out/bin/cli-proxy-api"
    '';
  };

  # gateway.sh ends in main, so it stays last.
  gatewaySource = lib.concatMapStrings builtins.readFile [ ../tools/gateway-limits.sh ../tools/gateway-offer.sh ../tools/gateway.sh ];
  gatewayFile = pkgs.writeText "gateway.sh" gatewaySource;

  # Copied out of claude-tools, so the server does not carry the other tools.
  programOnly = name: pkgs.runCommand name { meta.mainProgram = name; } ''
    install -D -m 755 -- ${claude-tools}/bin/${name} "$out/bin/${name}"
  '';

  net-confine = programOnly "net-confine";
  tmux = import ./tmux.nix { inherit pkgs programOnly; };
  usage = import ./usage.nix { inherit pkgs programOnly; };

  gatewayScript = pkgs.writeShellApplication {
    name = "claude-gateway";
    runtimeInputs = [ pkgs.coreutils pkgs.curl pkgs.jq pkgs.systemd pkgs.util-linux cliproxyapi tmux.jail-tmux usage.claude-gateway-stats ];
    runtimeEnv = {
      CLAUDE_GATEWAY_CLAUDE_VERSION = claude-code.version;
      CLAUDE_GATEWAY_PORT = toString net.gatewayPort;
      CLAUDE_GATEWAY_HETZNER_URL = hetzner.baseUrl;
      CLAUDE_GATEWAY_HETZNER_MODELS = toString (builtins.attrNames hetzner.models);
      CLAUDE_GATEWAY_HETZNER_VISION_MODELS = toString (builtins.attrNames (lib.filterAttrs (_: model: model.vision or false) hetzner.models));
    };
    text = gatewaySource;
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

  # Only this scan sees host /proc and the running jobs and sessions; the worker runs
  # repo-controlled git and cargo code, so it gets its own PID namespace.
  agentSweep = pkgs.writeShellApplication {
    name = "agent-sweep";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.findutils
      pkgs.util-linux
    ];
    text = ''
      manager=''${AGENT_SWEEP_USER_CGROUP:-/sys/fs/cgroup/user.slice/user-$UID.slice/user@$UID.service}

      {
        rc=0
        find /proc/[0-9]*/cwd /proc/[0-9]*/fd -maxdepth 1 -type l -printf '%l\0' 2>/dev/null || rc=$?

        # find fails routinely on vanished or foreign pids; only a signal death means a cut-off scan.
        if ((rc < 128)) && ${claude-tools}/bin/agent-sweep-jobs "$manager" "$HOME" \
          "''${XDG_RUNTIME_DIR:?}/claude-session"; then
          printf 'agent-sweep: scan complete\0'
        fi
      } | unshare --user --map-current-user --pid --fork --kill-child --mount-proc \
        ${agentSweepWorker}/bin/agent-sweep-worker "$@"
    '';
  };

  configInstall = pkgs.writeShellApplication {
    name = "claude-config-install";
    runtimeInputs = [ pkgs.coreutils pkgs.diffutils pkgs.jq ];
    text = builtins.readFile ../tools/config-install.sh;
  };

in {
  inherit cliproxyapi graphify net-confine;

  impeccable = import ../profile/impeccable.nix { inherit inputs pkgs; };
  claude-mem-marketplace = claudeMem.marketplace;
  claude-mem-tree-sitter-libs = claudeMem.grammarLibs;
  claude-mem-sync-hub = pkgs.callPackage ./claude-mem-sync-hub { };
  claude-mem-sync-test = pkgs.callPackage ./claude-mem-sync-test {
    clientWith = sync: (claudeMemWith sync).marketplace;
  };

  # nixpkgs has no axe-core; ux-reviewer loads this file into each page, so the audit needs no network.
  axe-core = pkgs.runCommand "axe.min.js" {
    src = pkgs.fetchurl {
      url = "https://registry.npmjs.org/axe-core/-/axe-core-4.14.0.tgz";
      hash = "sha512-9WTZxEjsZ7b13TH8JPmbV2z8CHbl80/2hm3XPEG4JgNdQLK81IBRXmSxHfMAOkSqQeRxT/0dwNDz2GOm3zzpcQ==";
    };
  } ''
    tar -xzOf "$src" package/axe.min.js >"$out"
  '';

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

  # Referenced through this checked derivation so the settings only build when the offline
  # tests pass; util-linux's `script` gives the loop test a terminal in the sandbox.
  claude-code-hooks = pkgs.symlinkJoin {
    name = "claude-code-hooks";
    allowSubstitutes = true;
    paths = lib.mapAttrsToList (name: { env ? { }, tools ? [ ], source }: scriptWith env tools name source) {
      claude-agents-state.source = ../profile/hooks/agents-state.sh;
      claude-away-retry.source = ../profile/hooks/away-retry.sh;
      claude-bash-guard.source = ../profile/hooks/bash-guard.sh;
      claude-child-git-guard.source = ../profile/hooks/child-git-guard.sh;
      claude-coding-standards = {
        env.CLAUDE_CODING_STANDARDS_DIR = "${../profile/skills/coding-standards}";
        source = ../profile/hooks/coding-standards.sh;
      };
      claude-context-guard.source = ../profile/hooks/context-guard.sh;
      claude-delegate-guard.source = ../profile/hooks/delegate-guard.sh;
      claude-graphify-update = {
        tools = [ graphify pkgs.git ];
        source = ../profile/hooks/graphify-update.sh;
      };
      claude-handoff-loop = {
        env = {
          CLAUDE_ORCHESTRATOR_PROMPT = "${orchestrator}";
          CLAUDE_META_PROMPT = "${pkgs.concatText "claude-meta-prompt.md" [ orchestrator ../profile/meta.md ]}";
          CLAUDE_CHILD_PROMPT = "${pkgs.concatText "claude-child-prompt.md" [ orchestrator ../profile/child.md ]}";
        };
        source = ../profile/hooks/loop.sh;
      };
      claude-handoff-restart.source = ../profile/hooks/handoff-restart.sh;
      claude-handoff-resume.source = ../profile/hooks/handoff-resume.sh;
      claude-message-time.source = ../profile/hooks/message-time.sh;
      claude-ssh-reason-guard.source = ../profile/hooks/ssh-reason-guard.sh;
      claude-statusline.source = ../profile/hooks/statusline.sh;
      claude-subagent-statusline.source = ../profile/hooks/subagent-statusline.sh;
      claude-task-session.source = ../profile/hooks/task-session.sh;
      claude-write-scratch-guard.source = ../profile/hooks/write-scratch-guard.sh;
    };
    nativeBuildInputs = [ pkgs.git pkgs.jq pkgs.util-linux graphify ];
    postBuild = ''
      for test in ${../profile/hooks-test}/*.test.sh; do
        ${pkgs.bash}/bin/bash "$test" "$out/bin"
      done
    '';
  };

  # The profile loads the mod from here, so it only builds when its offline test passes.
  claude-router = pkgs.runCommand "claude-router" { nativeBuildInputs = [ pkgs.nodejs ]; } ''
    node ${../profile/mods/claude-router.test.mjs} ${../profile/mods/claude-router}/hooks/register.js
    cp -r -- ${../profile/mods/claude-router} "$out"
  '';

  claude-agent-view = pkgs.runCommand "claude-agent-view" { nativeBuildInputs = [ pkgs.nodejs ]; } ''
    node ${../profile/mods/claude-agent-view.test.mjs} ${../profile/mods/claude-agent-view}/hooks/register.js
    cp -r -- ${../profile/mods/claude-agent-view} "$out"
  '';

  inherit claude-tools;

  # Its own derivation, so the jail's PATH entry offers host-run and jail-job and not the broker.
  host-run = pkgs.runCommand "host-run" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/host-run "$out/bin/host-run"
    ln -s -- ${claude-tools}/bin/jail-job "$out/bin/jail-job"
  '';

  # Its own derivation, so the jail's PATH entry offers the client of the GitHub filter and not the filter.
  claude-github = pkgs.runCommand "claude-github" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/claude-github "$out/bin/claude-github"
  '';

  # Its own derivation, so the meta orchestrator's PATH entry offers task-launch and task-status and not the launcher.
  task-launch = pkgs.runCommand "task-launch" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/task-launch "$out/bin/task-launch"
    ln -s -- ${claude-tools}/bin/task-status "$out/bin/task-status"
  '';

  # The jail's GIT_SSH_COMMAND, the client of ssh-filter's git relay.
  claude-git-ssh = pkgs.runCommand "claude-git-ssh" { } ''
    mkdir -p -- "$out/bin"
    ln -s -- ${claude-tools}/bin/claude-git-ssh "$out/bin/claude-git-ssh"
  '';

  claude-gateway = pkgs.runCommand "claude-gateway-checked" {
    nativeBuildInputs = [ pkgs.bubblewrap pkgs.jq pkgs.util-linux tmux.jail-tmux ];
  } ''
    ${pkgs.bash}/bin/bash ${../tools/gateway.test.sh} ${gatewayFile}
    ${pkgs.bash}/bin/bash ${../tools/gateway-limits.test.sh} ${gatewayFile}
    ${pkgs.bash}/bin/bash ${../tools/gateway-offer.test.sh} ${gatewayFile}
    ${pkgs.bash}/bin/bash ${../tools/gateway-reset-offer.test.sh} ${gatewayFile}
    ${pkgs.bash}/bin/bash ${../tools/gateway-choose.test.sh} ${gatewayFile}
    mkdir -p -- "$out/bin"
    ln -s -- ${lib.getExe gatewayScript} "$out/bin/"
  '';

  claude-gateway-wire = pkgs.runCommand "claude-gateway-wire-checked" {
    nativeBuildInputs = [ cliproxyapi pkgs.curl pkgs.jq pkgs.python3 pkgs.util-linux usage.claude-gateway-stats usage.claude-usage-hub ];
  } ''
    ${pkgs.bash}/bin/bash ${../tools/gateway-wire.test.sh} ${gatewayFile} ${../tools/fake-upstream.py} ${usage.claude-prices}
    touch -- "$out"
  '';

  claude-config-install = pkgs.runCommand "claude-config-install-checked" {
    nativeBuildInputs = [ pkgs.jq pkgs.util-linux ];
  } ''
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
} // tmux // usage
// import ./review-relay.nix { inherit pkgs inputs programOnly; }
// import ./net-confine.nix { inherit pkgs inputs net-confine; inherit (usage) claude-gateway-stats claude-prices; claude-gateway = gatewayScript; }
// import ./review.nix { inherit pkgs inputs claude-tools review; }
