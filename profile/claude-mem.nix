# claude-mem pinned and built without runtime downloads: the plugin marketplace and the
# tree-sitter grammars smart-explore loads. Chroma stays disabled, so it is not packaged.
# With sync = { port, dataDir, excludeProjects }, the worker syncs dataDir through the proxy on that loopback port.
{ pkgs, claude, gatewayPort, sync ? null }:
let
  inherit (pkgs) lib;
  inherit (pkgs.callPackage ../pkgs/claude-mem-src.nix { }) version src;

  # claude-mem swaps the gateway settings for the user's OAuth token, so the observer drops every handed
  # provider and token and restores the gateway if the session has a key. An invalid key file is fatal.
  observer = pkgs.writeShellApplication {
    name = "claude-mem-observer";
    text = ''
      unset CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN ANTHROPIC_BASE_URL \
        CLAUDE_CODE_USE_BEDROCK CLAUDE_CODE_USE_VERTEX CLAUDE_CODE_USE_FOUNDRY \
        CLAUDE_CODE_USE_ANTHROPIC_AWS CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD CLAUDE_CODE_USE_MANTLE \
        ANTHROPIC_BEDROCK_BASE_URL ANTHROPIC_VERTEX_BASE_URL ANTHROPIC_FOUNDRY_BASE_URL \
        ANTHROPIC_AWS_BASE_URL ANTHROPIC_GOOGLE_CLOUD_BASE_URL ANTHROPIC_BEDROCK_MANTLE_BASE_URL \
        CLAUDE_CODE_SKIP_BEDROCK_AUTH CLAUDE_CODE_SKIP_VERTEX_AUTH CLAUDE_CODE_SKIP_FOUNDRY_AUTH \
        CLAUDE_CODE_SKIP_ANTHROPIC_AWS_AUTH CLAUDE_CODE_SKIP_ANTHROPIC_GOOGLE_CLOUD_AUTH CLAUDE_CODE_SKIP_MANTLE_AUTH

      if [[ -n "''${CLAUDE_GATEWAY_KEY_FILE-}" ]]; then
        if [[ ! -r "$CLAUDE_GATEWAY_KEY_FILE" ]] || ! key=$(<"$CLAUDE_GATEWAY_KEY_FILE") || [[ ! "$key" =~ ^[0-9a-f]{64}$ ]]; then
          echo "Fatal: claude-mem observer has no valid gateway key in CLAUDE_GATEWAY_KEY_FILE." >&2
          exit 1
        fi
        export ANTHROPIC_AUTH_TOKEN=$key ANTHROPIC_BASE_URL=http://127.0.0.1:${toString gatewayPort}
      fi
      exec ${lib.getExe claude} "$@"
    '';
  };

  # Integrity from plugin/bun.lock.
  zod = pkgs.fetchurl {
    url = "https://registry.npmjs.org/zod/-/zod-4.4.3.tgz";
    hash = "sha512-ytENFjIJFl2UwYglde2jchW2Hwm4GJFLDiSXWdTrJQBIN9Fcyp7n4DhxJEiWNAJMV1/BqWfW/kkg71UDcHJyTQ==";
  };

  grammarPackages = {
    javascript = "tree-sitter-javascript";
    typescript = "tree-sitter-typescript/typescript";
    tsx = "tree-sitter-typescript/tsx";
    python = "tree-sitter-python";
    go = "tree-sitter-go";
    rust = "tree-sitter-rust";
    ruby = "tree-sitter-ruby";
    java = "tree-sitter-java";
    c = "tree-sitter-c";
    cpp = "tree-sitter-cpp";
    kotlin = "tree-sitter-kotlin";
    swift = "tree-sitter-swift";
    php = "tree-sitter-php/php";
    lua = "@tree-sitter-grammars/tree-sitter-lua";
    scala = "tree-sitter-scala";
    bash = "tree-sitter-bash";
    haskell = "tree-sitter-haskell";
    zig = "@tree-sitter-grammars/tree-sitter-zig";
    css = "tree-sitter-css";
    scss = "tree-sitter-scss";
    toml = "@tree-sitter-grammars/tree-sitter-toml";
    yaml = "@tree-sitter-grammars/tree-sitter-yaml";
    sql = "@derekstride/tree-sitter-sql";
    markdown = "@tree-sitter-grammars/tree-sitter-markdown";
  };

  grammarLibs = pkgs.linkFarm "claude-mem-tree-sitter-libs" (
    lib.mapAttrsToList (language: _: {
      name = "${language}.so";
      path = "${pkgs.tree-sitter-grammars."tree-sitter-${language}"}/parser";
    }) grammarPackages
  );

  # Only package.json is needed: smart-explore resolves it to decide the
  # language is installed, then queries through the prebuilt library.
  grammarStubs = lib.concatStrings (
    lib.mapAttrsToList (_: package: ''
      mkdir -p -- "node_modules/${package}"
      printf '{"name":"%s","version":"0.0.0"}\n' "${package}" >"node_modules/${package}/package.json"
    '') grammarPackages
  );

  posthog = [
    "https://us.i.posthog.com"
    "https://eu.i.posthog.com"
    "https://us-assets.i.posthog.com"
    "https://eu-assets.i.posthog.com"
  ];
  hostedEndpoints = {
    "worker-service.cjs" = [
      "https://sync.cmem.ai"
      "https://cmem.ai"
      "https://api.telegram.org"
      "https://openrouter.ai/api/v1/chat/completions"
      "https://generativelanguage.googleapis.com/v1beta/models"
    ] ++ posthog;
    "server-service.cjs" = [
      "https://sync.cmem.ai"
      "https://openrouter.ai/api/v1/chat/completions"
      "https://generativelanguage.googleapis.com/v1beta/models"
      "https://api.anthropic.com"
    ];
    "transcript-watcher.cjs" = [ "https://sync.cmem.ai" ] ++ posthog;
    "context-generator.cjs" = [ "https://sync.cmem.ai" "https://cmem.ai" ];
    "mcp-server.cjs" = [ "https://sync.cmem.ai" ];
  };
  unplugEndpoints = lib.concatStrings (
    lib.mapAttrsToList (file: urls: ''
      substituteInPlace scripts/${file}${lib.concatMapStrings (url: " --replace-fail '${url}' 'http://127.0.0.1:9'") urls}
    '') hostedEndpoints
  );

  # A project's .claude/settings.json env reaches the worker, so the env pins are only defaults:
  # telemetry consent, error reports and the server runtime target are fixed off here, and so is cloud
  # sync, unless it is fixed to the proxy.
  doNotTrack = [ ''.DO_NOT_TRACK;return e===void 0||e===""?!1:e!=="0"&&e!=="false"}'' ".DO_NOT_TRACK;return!0}" ];
  errorReports = [
    ''.CLAUDE_MEM_TELEMETRY_ERRORS?.toLowerCase();return!(e==="0"||e==="false"||e==="off")}''
    ".CLAUDE_MEM_TELEMETRY_ERRORS?.toLowerCase();return!1}"
  ];
  serverTarget = [ "_BETA_PROJECT_ID);if(!" "_BETA_PROJECT_ID);return null;if(!" ];
  syncOff = [
    [ ''CLAUDE_MEM_CLOUD_SYNC_TOKEN!==""&&'' ''CLAUDE_MEM_CLOUD_SYNC_TOKEN!==""&&!1&&'' ]
    [ ''isConfigured(){return this.token!==""&&this.userId!==""&&this.hubUrl!==""}'' "isConfigured(){return!1}" ]
  ];

  # The settings path and the database path share one data directory, so the path check also keeps
  # another database out. Bun would send even loopback requests through a proxy variable.
  syncPin = [
    "static loadFromFile(e,r=!0){"
    (lib.concatStrings [
      "static loadFromFile(e,r=!0){"
      "for(let k of Object.keys(process.env))/^(CLAUDE_MEM_CLOUD_SYNC_.*|(https?|all|no|ftp)_proxy)$/i.test(k)&&delete process.env[k];"
      "let s=this.loadUnpinned(e,r),d=s.CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID,"
      ''on=e===${builtins.toJSON "${sync.dataDir}/settings.json"}&&typeof d=="string"&&d!=="";''
      ''return{...s,CLAUDE_MEM_CLOUD_SYNC_TOKEN:on?"claude-jail":"",CLAUDE_MEM_CLOUD_SYNC_USER_ID:on?"claude-nix":"",''
      ''CLAUDE_MEM_CLOUD_SYNC_HUB_URL:on?"http://127.0.0.1:${toString sync.port}":"",CLAUDE_MEM_CLOUD_SYNC_WS:"false"}}''
      "static loadUnpinned(e,r=!0){"
    ])
  ];
  noPrompts = [
    [ "up.synced_at IS NULL AND up.origin_device_id IS NULL" "0" ]
    [ "requeuePromptSync(e){" "requeuePromptSync(e){return;" ]
    [ "if(c?.isConfigured()){if(!c.status().deviceId)" ''if(s!=="prompt"&&c?.isConfigured()){if(!c.status().deviceId)'' ]
  ];
  # Each name is an SQL string inside a JavaScript template literal; replaceVars would take @name@ as its own.
  # The slash makes a name cover its worktrees, <name>/<worktree>, and no longer name; LIKE would read % and _.
  notExcluded = lib.concatMapStrings (name: let
    prefix = "'${lib.replaceStrings [ "'" "\\" "`" "$" "@" ] [ "''" "\\\\" "\\`" "\\$" "\\x40" ] name}/'";
  in " AND substr(project||'/',1,length(${prefix}))<>${prefix}") sync.excludeProjects;
  excludeFrom = table: let
    unsynced = "FROM ${table}\n      WHERE synced_at IS NULL AND origin_device_id IS NULL";
  in [ unsynced "${unsynced}${notExcluded}" ];
  # What is quarantined is never sent again, so a locked database has to fail the flush, which retries.
  retryLocked = [
    [
      "catch(s){this.quarantineContent(e,r,n,s)}}async sendOps("
      "catch(s){if(/^SQLITE_(BUSY|LOCKED)/.test(s?.code))throw s;this.quarantineContent(e,r,n,s)}}async sendOps("
    ]
    [
      "catch(o){let a=o instanceof Error?o.message:String(o);this.quarantineMutation(i,a)}"
      "catch(o){if(/^SQLITE_(BUSY|LOCKED)/.test(o?.code))throw o;let a=o instanceof Error?o.message:String(o);this.quarantineMutation(i,a)}"
    ]
  ];
  tokenBanner = [
    " (connecting another machine can rotate it). Reconnect at http://127.0.0.1:9 (Connect), then restart claude-mem."
    ". Put a valid hub token into the file named by claude.memSync.tokenFile on the host and run `systemctl --user restart claude-mem-sync` there; sync resumes within about an hour or at the next session start."
  ];
  syncOn = [ syncPin ] ++ noPrompts ++ retryLocked ++ [ tokenBanner ]
    ++ lib.optionals (sync.excludeProjects != [ ]) (map excludeFrom [ "observations" "session_summaries" ]);

  hostedGates = {
    "worker-service.cjs" = [ doNotTrack errorReports serverTarget ] ++ (if sync == null then syncOff else syncOn);
    "transcript-watcher.cjs" = [ doNotTrack errorReports serverTarget ];
    "mcp-server.cjs" = [ serverTarget ];
  } // lib.optionalAttrs (sync != null) { "context-generator.cjs" = [ tokenBanner ]; };
  closeGates = lib.concatStrings (
    lib.mapAttrsToList (file: pairs: ''
      substituteInPlace scripts/${file}${
        lib.concatMapStrings (p: " --replace-fail ${lib.escapeShellArgs p}") pairs
      }
    '') hostedGates
  );

  # Claude Code caches a plugin by its manifest version, so the build's own hash goes into it.
  # claude-mem reads that cache directory name back as the version its worker must report.
  pluginVersion = "${version}-nix.${builtins.substring 0 8 (builtins.hashString "sha256" (builtins.readFile ./claude-mem/install.sh + builtins.toJSON (installValues version)))}";

  installValues = stamp: {
    inherit stamp version src zod unplugEndpoints closeGates grammarStubs;
    nodeBinPath = lib.makeBinPath [ pkgs.nodejs pkgs.bun ];
    node = lib.getExe pkgs.nodejs;
    observer = lib.getExe observer;
    hostCheck = ./claude-mem/host-check.js;
    readOnlyHint = ./claude-mem/read-only-hint.js;
    treeSitter = lib.getExe pkgs.tree-sitter;
    treeSitterVersion = pkgs.tree-sitter.version;
    markdownGrammar = grammarPackages.markdown;
  };

  marketplace = pkgs.stdenvNoCC.mkDerivation {
    pname = "claude-mem-marketplace";
    inherit version src;
    nativeBuildInputs = [ pkgs.jq ];
    dontConfigure = true;
    dontBuild = true;
    dontFixup = true;
    installPhase = ''
      runHook preInstall
      source ${pkgs.replaceVars ./claude-mem/install.sh (installValues pluginVersion)}
      runHook postInstall
    '';
  };
in
{
  inherit marketplace grammarLibs;
}
