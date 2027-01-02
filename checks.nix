# Checks of the modules, the profile and the jail's git access.
{ inputs, pkgs, lib, system, rust, packages }:
let
  systemWith = gateway: homeNet: hetznerKeyFile: jail: inputs.nixpkgs.lib.nixosSystem {
    modules = [
      inputs.self.nixosModules.default
      inputs.home-manager.nixosModules.home-manager
      {
        nixpkgs.hostPlatform = system;
        nixpkgs.config.allowUnfree = true;
        boot.loader.grub.enable = false;
        fileSystems."/" = { device = "none"; fsType = "tmpfs"; };
        system.stateVersion = "26.05";
        services.resolved.enable = true;
        claude.enable = true;
        users.users.alice.isNormalUser = true;
        home-manager.useGlobalPkgs = true;
        home-manager.users.alice = {
          imports = [ inputs.self.homeModules.profile ];
          home.stateVersion = "26.05";
          home.enableNixpkgsReleaseCheck = false;
          claude.enable = true;
          claude.net = homeNet;
          claude.gitlab = { enable = true; apiUrl = "https://gitlab.example.com"; tokenFile = "/run/agenix/gitlab-token"; };
          # All on in `fixture` and off in `plain`, so the check sees both values.
          claude.gateway = let on = hetznerKeyFile != null; in lib.recursiveUpdate { default = on; stats = { enable = on; push = if on then usagePush else null; }; watch.enable = on; } gateway;
          claude.memSync = lib.mkIf (hetznerKeyFile != null) { enable = true; hubUrl = "https://memory.example.com"; tokenFile = "/run/agenix/claude-mem-sync-token"; };
          claude.review = lib.mkIf (hetznerKeyFile != null) { enable = true; url = "https://review.example.com"; frameUrl = "https://review-frame.example.com"; tokenFile = "/run/agenix/claude-review-token"; };
          claude.gh = lib.mkIf (hetznerKeyFile != null) { enable = true; tokenFile = "/run/agenix/github-token"; };
          claude.hetzner.keyFile = hetznerKeyFile;
          claude.jail = jail;
        };
      }
    ];
  };
  hostWith = gateway: homeNet: hetznerKeyFile: jail: (systemWith gateway homeNet hetznerKeyFile jail).config;
  host = hostWith { };
  usagePush = { url = "https://usage.example.com:8443"; tokenFile = "/run/agenix/claude-usage-token"; };
  httpsFetch = { "github.com" = [ "NixOS" "nix-community" ]; "git.example.org" = { except = [ "acme" "widgets/private" ]; }; };
  fixture = host { } "/run/secrets/hetzner/inference-token" { inherit httpsFetch; promptTimeout = 540; };
  gitSuffixFailures = lib.filter (a: !a.assertion) (host { } null { httpsFetch."git.example.org" = { except = [ "acme/x.git" ]; }; }).assertions;
  plain = host { } null { };
  phraseHome = unlockPhraseFile: jail: (host { } null ({ inherit unlockPhraseFile; sshAgentUnlock = "/run/unlock"; } // jail)).home-manager.users.alice;
  phraseFile = "/home/alice/.config/claude-unlock-phrase";
  # Each file with the text of the one assertion on it that must fail, or null for none.
  phraseCases = map (case: { jail = { }; } // case) ([
    { file = phraseFile; expected = null; }
    { file = "/run/agenix/phrase"; expected = null; }
    { file = phraseFile; jail.sshAgentUnlock = null; expected = "needs claude.jail.sshAgentUnlock"; }
    { file = "/home/alice/notes/phrase"; jail.extraBindPaths = [ "notes" ]; expected = "must not lie in"; }
  ] ++ map (file: { inherit file; expected = "must be an absolute path"; })
    [ "phrase" "/nix/store/phrase" "/home/alice/.config/../Code/phrase" ]
  ++ map (file: { inherit file; expected = "must not lie in"; }) [ "/home/alice/Code/phrase" "/home/alice/.cache/phrase" ]);
  isPhraseCaseMet = { file, jail, expected }:
    let failures = lib.filter (a: !a.assertion && lib.hasInfix "claude.jail.unlockPhraseFile" a.message) (phraseHome file jail).assertions; in
    if expected == null then failures == [ ] else lib.length failures == 1 && lib.hasInfix expected (lib.head failures).message;
  # The relay serves only git.example.org of these: github.com appears with a port, a marker, another case or a bad key,
  # and git_lab.example.org is no host name the relay accepts.
  statsAlice = (hostWith { stats.enable = true; } { } null {
    httpsFetch = httpsFetch // { "git_lab.example.org" = [ "acme" ]; };
    knownHosts = [
      "[github.com]:2222,git.example.org,git_lab.example.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB"
      "@cert-authority github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB"
      "GitHub.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB"
      "github.com ssh-ed25519 not-base64"
    ];
  }).home-manager.users.alice;
  relayed = statsAlice.claude.internal.jailConfig;
  # Without a push, so it also serves as the case with the review relay on and no push.
  mismatchHost = hostWith { stats.push = null; } { gatewayPort = 18318; } "/run/agenix/hetzner-token" { };
  mismatchFailures = lib.filter (a: !a.assertion) mismatchHost.assertions;
  unconfinableHost = (inputs.nixpkgs.lib.nixosSystem {
    modules = [ inputs.self.nixosModules.default ({ pkgs, lib, ... }: {
      nixpkgs.hostPlatform = system;
      claude.enable = true;
      # The option calls extend on its value, so this stand-in for an old kernel does not depend on one that nixpkgs still has.
      boot.kernelPackages.extend = _: pkgs.linuxPackages // { kernel = pkgs.linuxPackages.kernel // { version = "6.11"; }; };
      security.lsm = lib.mkForce [ "yama" ];
    }) ];
  }).config;
  managedSettings = builtins.fromJSON fixture.environment.etc."claude-code/managed-settings.json".text;
  alice = fixture.home-manager.users.alice;
  inherit (alice.claude.jail) presets;
  plainAlice = plain.home-manager.users.alice;
  statsUnit = alice.systemd.user.services.claude-gateway-stats.Service;
  # The push without the statistics trips an assertion, and switches nothing on.
  watchHost = hostWith { watch.enable = true; stats.push = usagePush; } { } null { };
  gatewayStates = [
    { watch = true; stats = true; home = alice; }
    { watch = true; stats = false; home = watchHost.home-manager.users.alice; }
    { watch = false; stats = true; home = statsAlice; }
    { watch = false; stats = false; home = plainAlice; }
  ];
  # What each of claude.gateway.watch and claude.gateway.stats switches on, and nothing of it without them.
  followsOptions = { watch, stats, home }:
    let
      inherit (home.systemd.user) services timers;
      inherit (home.claude.internal) jailConfig packages;
      names = lib.optional watch "claude-gateway-watch" ++ lib.optional stats "claude-gateway-stats";
      companions = units: lib.filter (lib.hasPrefix "claude-gateway-") (lib.attrNames units);
      cleanup = home.home.activation.claudeGatewayReport.data or "";
    in
    companions services == lib.naturalSort names && companions timers == lib.naturalSort names
    && lib.all (name: lib.all (unit: unit.Unit.BindsTo == "claude-gateway.service" && unit.Unit.After == "claude-gateway.service") [ services.${name} timers.${name} ]) names
    && services.claude-gateway.Unit.Wants or [ ] == map (name: "${name}.timer") names
    && lib.filter (lib.hasSuffix "=1") (services.claude-gateway.Service.Environment or [ ])
      == lib.optional stats "CLAUDE_GATEWAY_STATS=1" ++ lib.optional watch "CLAUDE_GATEWAY_WATCH=1"
    && jailConfig.gatewayReport == (watch || stats)
    && (jailConfig.tmuxConf == "${packages.jail-tmux-conf}") == !watch
    && lib.all (file: lib.hasInfix "/.local/state/claude-gateway-${file}" cleanup == !watch) [ "report/limits.txt" "usage/limits.json" ]
    && lib.all (file: lib.hasInfix "/.local/state/claude-gateway-${file}" cleanup == (home.claude.gateway.stats.push == null)) [ "report/stats.txt" "report/stats.new" "stats/rollup/peers" "stats/sync.json" ];
  confine = ports: "${packages.net-confine}/bin/net-confine ${ports}--";
  # The gateway unit with everything off.
  plainGatewayService = {
    ExecStart = [ "${confine "--connect 443 --connect 53 --bind 18317 "} ${packages.claude-gateway}/bin/claude-gateway start" ];
    BindPaths = "%h/.local/state/claude-gateway";
    BindReadOnlyPaths = [ "-/run/systemd/resolve" ];
    Environment = [ ];
    InaccessiblePaths = [ "-/dev/pts" "-/nix/var/nix/daemon-socket" "-/var/lib/systemd/coredump" "-/var/log/journal" ];
    LimitCORE = 0;
    LockPersonality = true;
    MemoryDenyWriteExecute = true;
    MemoryMax = "512M";
    NoNewPrivileges = true;
    PrivateDevices = true;
    PrivateTmp = true;
    ProtectControlGroups = true;
    ProtectHome = "tmpfs";
    ProtectSystem = "strict";
    Restart = "on-failure";
    RestartSec = 5;
    RestrictAddressFamilies = "AF_INET AF_INET6 AF_UNIX";
    RestrictNamespaces = true;
    SystemCallFilter = "@system-service";
    TemporaryFileSystem = "/run:ro";
    UMask = "0077";
  };
  usageHubHost = (inputs.nixpkgs.lib.nixosSystem {
    modules = [ inputs.self.nixosModules.usage-hub { nixpkgs.hostPlatform = system; } ];
  }).config;
  reviewRelayHost = (inputs.nixpkgs.lib.nixosSystem {
    modules = [ inputs.self.nixosModules.review-relay { nixpkgs.hostPlatform = system; } ];
  }).config;
  reviewPort = toString alice.claude.net.reviewPort;
  reviewUnit = alice.systemd.user.services.claude-review-tunnel.Service;
  memSyncPort = toString alice.claude.net.memSyncPort;
  memSyncUnit = alice.systemd.user.services.claude-mem-sync.Service;
  ghUnit = alice.systemd.user.services.claude-gh.Service;
  # claude.gh is off without a key for Hetzner.
  githubHome = hetznerKeyFile: ((systemWith { } { } hetznerKeyFile { }).extendModules {
    modules = [ { home-manager.users.alice.claude.githubMcp = { enable = true; tokenFile = "/run/agenix/github-mcp-token"; }; } ];
  }).config.home-manager.users.alice;
  githubAlice = githubHome null;
  github = githubAlice.systemd.user;
  githubServices = [ github.services.claude-github-proxy github.services."claude-github-server@" ];
  routing = import ./profile/routing.nix;
  hetznerModels = (import ./lib/hetzner.nix).models;
  hetznerRoutes = [ routing.hetzner.main routing.hetzner.subagentDefault ] ++ lib.attrValues routing.hetzner.agents;
  # Whether the gateway and the watch unit of a home hide exactly these token files.
  hidesTokens = home: files: lib.all (name: home.systemd.user.services.${name}.Service.InaccessiblePaths == plainGatewayService.InaccessiblePaths ++ map (file: "-${file}") files) [ "claude-gateway" "claude-gateway-watch" ];
  # Spelled out rather than imported from lib/secrets.nix, so that a mask dropped there fails the check.
  secretMasks = map (dir: "-/run/${dir}") [ "agenix" "agenix.d" "keys" "secrets" "secrets.d" "secrets-for-users" "secrets-for-users.d" ]
    ++ [ "-/var/lib/systemd/coredump" "-/var/log/journal" "-/run/log/journal" ];
  modelVars = env: lib.attrValues (lib.filterAttrs (name: _: lib.hasSuffix "_MODEL" name) env);
  frontmatter = text: lib.splitString "\n" (lib.elemAt (lib.splitString "---\n" text) 1);
  # An agent without a list gets every tool of the session, those of its MCP servers included.
  hasFixedTools = text: let lines = frontmatter text; in
    lib.any (line: builtins.match "tools: .+" line != null) lines
    && !lib.any (line: builtins.match "tools: .*(github|[*]).*|mcpServers: .*github.*" line != null) lines;
  # What the profile and the module give the sessions of a home for GitHub over MCP.
  githubEntries = home: {
    servers = lib.attrValues (lib.filterAttrs (name: _: name == "github") home.programs.claude-code.mcpServers);
    permissions = lib.filter (lib.hasInfix "github") home.claude.settings.permissions.allow;
    notes = lib.count (lib.hasInfix "claude-github") home.claude.settings.autoMode.environment;
  };
  # Checks that all tmux configurations of a home give a popup key its program, and none without the module's option.
  popupProgram = home: option: command: more:
    assert lib.assertMsg (plainAlice.claude.internal.jailConfig.tmuxConf == "${plainAlice.claude.internal.packages.jail-tmux-conf}")
      "F6 or F7 is configured without its option";
    pkgs.runCommand "${option}-checked" { nativeBuildInputs = [ pkgs.jq packages.jail-tmux ]; } ''
      attach=${lib.getExe (lib.findFirst (package: package.name == "claude-attach") null home.home.packages)}
      task=$(grep -o '/nix/store/[^ ]*-claude-task.json' "$attach")
      confs=$(jq -r '.tmuxConf, .childTmuxConf' "$task")

      for conf in ${home.claude.internal.jailConfig.tmuxConf} $confs; do
        program=$(tmux -S "$TMPDIR/s" -f "$conf" start-server \; show-options -gv @${option})
        [[ -x $program ]] || { echo "$conf sets @${option} to $program" >&2; exit 1; }
        grep -qxF -- ${lib.escapeShellArg command} "$program" || { echo "$program runs another program" >&2; exit 1; }
        ${more}
      done

      touch -- "$out"
    '';
  # The namespaces give the test port 443, and an /etc/hosts and a certificate store that lead every host to its stand-in.
  proxyCheck = name: arguments: pkgs.runCommand "claude-${name}-checked" {
    nativeBuildInputs = [ pkgs.bubblewrap pkgs.openssl pkgs.python3 ];
  } ''
    bwrap --unshare-user --unshare-net --uid 0 --gid 0 --cap-add CAP_NET_BIND_SERVICE --die-with-parent \
      --ro-bind /nix/store /nix/store --ro-bind /proc /proc --dev /dev --tmpfs /tmp --tmpfs /etc --tmpfs /home \
      --setenv HOME /home/alice --setenv TMPDIR /tmp --chdir /tmp \
      python3 -u ${arguments}
    touch -- "$out"
  '';
in
{
  # Models are chosen by the routing table; prose refers to agents by name.
  # The coding standards name placeholders as examples, so they are not searched for unfilled ones.
  profile-prose = let
    claude = alice.programs.claude-code;
    ownSkills = lib.attrNames (removeAttrs (builtins.readDir ./profile/skills) [ "coding-standards" ]);
    agents = pkgs.writeText "claude-agents.md" (lib.concatStrings (lib.attrValues claude.agents));
  in pkgs.runCommand "claude-profile-prose" { } ''
    prompt() { sed -n "s/^CLAUDE_$1_PROMPT=//p" ${alice.claude.jail.sessionLoop}; }
    orchestrator=$(prompt ORCHESTRATOR)
    texts=("$orchestrator" "$(prompt META)" "$(prompt CHILD)" ${claude.context} ${agents} ${lib.concatMapStringsSep " " (name: "${claude.skills.${name}}") ownSkills})
    ls -d -- "''${texts[@]}"
    if grep -RnE '@[A-Za-z][A-Za-z0-9]*@' "''${texts[@]}"; then
      echo "a prompt or skill has an unfilled placeholder" >&2
      exit 1
    fi
    grep -q '540 s, default No' "$orchestrator"
    grep -q 'at least 570 s' "$orchestrator"
    grep -q 'claude-gateway-report' ${claude.context}
    grep -q 'claude-gh/sock' ${claude.context}
    grep -q 'at least 570 s' ${claude.skills.away}/SKILL.md
    grep -q 'at least 570 s' ${claude.skills.pre-approve}/SKILL.md
    if grep -rnE -- '--push-grant request|grant\\?"?: ?\\?"request\\?",? *\\?"?(minutes|reason|commands)' ${./profile}; then
      echo "a file under profile/ shows an approval request without its mode" >&2
      exit 1
    fi
    if grep -rniE --include='*.md' '\b(fable|opus|sonnet|haiku)\b|claude-[a-z]+-[0-9]|GLM|Kolibri|Bienenelfe|Qwen' ${./profile}; then
      echo "a prose file under profile/ names a model" >&2
      exit 1
    fi
    touch -- "$out"
  '';
  # The command comes from the skill, so the check also sees that allowed-tools names it.
  limits-report = pkgs.runCommand "claude-limits-report-checked" { } ''
    skill=${alice.programs.claude-code.skills.limits}/SKILL.md
    run=$(sed -n 's/^allowed-tools: Bash(\(.*\))$/\1/p' "$skill")
    grep -qxF -- "!\`$run\`" "$skill" || { echo "allowed-tools does not name the command of the skill" >&2; exit 1; }
    export HOME=$TMPDIR
    report=$HOME/.local/state/claude-gateway-report

    expect() {
      local got
      got=$("$run")
      [[ $got == "$1" ]] || { printf 'expected:\n%s\ngot:\n%s\n' "$1" "$got" >&2; exit 1; }
    }

    no_limits="There is no limits.txt: claude.gateway.watch.enable is off, or the file has not been written yet. On the host, claude-gateway usage prints the limits."
    no_stats="There is no stats.txt: claude.gateway.stats.enable is off, or the file has not been written yet."
    expect "$no_limits"$'\n\n'"$no_stats"
    mkdir -p -- "$report"
    echo limits >"$report/limits.txt"
    expect $'limits\n\n'"$no_stats"
    echo stats >"$report/stats.txt"
    touch -d '-20 minutes' -- "$report/limits.txt"
    expect $'Warning: limits.txt is 20 minutes old.\nlimits\n\nstats'
    rm -- "$report/limits.txt"
    expect "$no_limits"$'\n\nstats'
    touch -- "$out"
  '';
  # The command comes from the skill, as above, and runs once with nearly every source missing.
  # The test gets the raw script, since writeShellApplication's PATH would shadow the fakes.
  away-check = pkgs.runCommand "claude-away-check-checked" { nativeBuildInputs = [ pkgs.git ]; } ''
    skill=${alice.programs.claude-code.skills.away}/SKILL.md
    run=$(sed -n 's/^allowed-tools: Bash(\(.*\))$/\1/p' "$skill")
    grep -qxF -- "   $run" "$skill" || { echo "allowed-tools does not name the command of the skill" >&2; exit 1; }
    HOME=$TMPDIR "$run"
    bash ${./profile/skills/away/check.test.sh} ${./profile/skills/away/check.sh}
    touch -- "$out"
  '';
  # The build sandbox has no network, so real git is asked only how it rewrites URLs.
  # The variables are the ones the launcher sets without the relay: every rule, numbered from 0.
  jail-git-https =
    let rules = alice.claude.internal.jailConfig.httpsFetch.always ++ alice.claude.internal.jailConfig.httpsFetch.withoutRelay; in
    assert lib.assertMsg (plain.home-manager.users.alice.claude.internal.jailConfig.httpsFetch == { always = [ ]; withoutRelay = [ ]; })
      "an empty claude.jail.httpsFetch gives the launcher rules";
    assert lib.assertMsg (lib.any (a: lib.hasInfix "must not end in `.git`" a.message) gitSuffixFailures)
      "an except entry ending in .git did not trip the assertion";
    assert lib.assertMsg (alice.claude.internal.jailConfig.httpsFetch.withoutRelay == [ ] && rules != [ ])
      "a claude.jail.httpsFetch host outside claude.jail.knownHosts loses its rules while the relay is active";
    assert lib.assertMsg (relayed.httpsFetch.withoutRelay != [ ] && lib.all (rule: lib.hasInfix "git.example.org" rule.key) relayed.httpsFetch.withoutRelay
      && !lib.any (rule: lib.hasInfix "git.example.org" rule.key) relayed.httpsFetch.always
      && lib.any (rule: lib.hasInfix "github.com" rule.key) relayed.httpsFetch.always
      && lib.any (rule: lib.hasInfix "git_lab.example.org" rule.key) relayed.httpsFetch.always)
      "claude.jail.httpsFetch rules are not split by the host names the relay serves";
    pkgs.runCommand "claude-jail-git-https" ({
      nativeBuildInputs = [ pkgs.git ];
      GIT_CONFIG_COUNT = toString (lib.length rules);
      GIT_TERMINAL_PROMPT = "0";
    } // lib.listToAttrs (lib.concatLists (lib.imap0 (i: { key, value }: [
      (lib.nameValuePair "GIT_CONFIG_KEY_${toString i}" key)
      (lib.nameValuePair "GIT_CONFIG_VALUE_${toString i}" value)
    ]) rules))) ''
      export HOME=$TMPDIR
      git init -q repo
      cd repo

      expect() {
        local got
        got=$("''${@:2}")
        echo "''${*:2} -> $got"
        [[ $got == "$1" ]] || { echo "expected $1" >&2; exit 1; }
      }

      expect https://github.com/NixOS/nix.git git ls-remote --get-url git@github.com:NixOS/nix.git
      expect https://github.com/NixOS/nix.git git ls-remote --get-url ssh://git@github.com/NixOS/nix.git
      expect https://github.com/nix-community/home-manager.git git ls-remote --get-url git@github.com:nix-community/home-manager.git

      git remote add scp git@github.com:NixOS/nix.git
      expect https://github.com/NixOS/nix.git git remote get-url scp
      expect git@github.com:NixOS/nix.git git remote get-url --push scp
      git remote add ssh ssh://git@github.com/NixOS/nix.git
      expect https://github.com/NixOS/nix.git git remote get-url ssh
      expect ssh://git@github.com/NixOS/nix.git git remote get-url --push ssh

      for url in git@github.com:NixOS-foo/x.git git@github.com:torvalds/linux.git ssh://git@github.com/NixOS-foo/x.git \
        ssh://git@github.com:22/NixOS/nix.git github.com:NixOS/nix.git; do
        expect "$url" git ls-remote --get-url "$url"
        git remote add other "$url"
        expect "$url" git remote get-url other
        expect "$url" git remote get-url --push other
        git remote remove other
      done

      # An explicit pushurl skips pushInsteadOf but still goes through insteadOf.
      git remote add pinned git@github.com:NixOS/nix.git
      git remote set-url --push pinned git@github.com:NixOS/nix.git
      expect https://github.com/NixOS/nix.git git remote get-url --push pinned

      # An except host rewrites everything but its entries; git takes the longest prefix.
      expect https://git.example.org/pub/x.git git ls-remote --get-url git@git.example.org:pub/x.git
      expect https://git.example.org/pub/x.git git ls-remote --get-url ssh://git@git.example.org/pub/x.git
      expect https://git.example.org/acme-labs/x.git git ls-remote --get-url git@git.example.org:acme-labs/x.git
      expect https://git.example.org/Acme/x.git git ls-remote --get-url git@git.example.org:Acme/x.git
      expect https://git.example.org/widgets/other.git git ls-remote --get-url git@git.example.org:widgets/other.git
      for url in git@git.example.org:acme/x.git ssh://git@git.example.org/acme/x.git git@git.example.org:widgets/private.git \
        git@git.example.org:widgets/private git@git.example.org:widgets/private-extra.git ssh://git@git.example.org:22/pub/x.git; do
        expect "$url" git ls-remote --get-url "$url"
      done
      git remote add pub git@git.example.org:pub/x.git
      expect https://git.example.org/pub/x.git git remote get-url pub
      expect git@git.example.org:pub/x.git git remote get-url --push pub
      git remote add pubssh ssh://git@git.example.org/pub/x.git
      expect ssh://git@git.example.org/pub/x.git git remote get-url --push pubssh
      git remote add kept git@git.example.org:acme/x.git
      git remote set-url --push kept git@git.example.org:acme/x.git
      expect git@git.example.org:acme/x.git git remote get-url --push kept
      git remote add moved git@git.example.org:pub/x.git
      git remote set-url --push moved git@git.example.org:pub/x.git
      expect https://git.example.org/pub/x.git git remote get-url --push moved

      touch -- "$out"
    '';
  # The relay's ssh is a stub serving a local repository, since the build sandbox has no network.
  jail-git-relay =
    let
      # The relay runs it with an empty environment, so it needs no PATH.
      relayedSsh = pkgs.writeShellScript "relayed-ssh" ''
        printf '%s\n' "$*" >>'@base@/relayed'
        command=''${!#}
        path=''${command#*" '"}
        cd '@base@' && exec "${pkgs.git}/bin/''${command%%" "*}" "''${path%"'"}"
      '';
      pathSsh = pkgs.writeShellScript "path-ssh" ''
        printf '%s\n' "$*" >>'@base@/prompted'
        exit 1
      '';
    in
    pkgs.runCommand "claude-jail-git-relay" { nativeBuildInputs = [ pkgs.git pkgs.openssh ]; } ''
      export HOME=$TMPDIR
      base=$PWD
      sockets=$(mktemp -d /tmp/relay.XXXXXX)
      mkdir path
      substitute ${relayedSsh} ssh --subst-var base
      substitute ${pathSsh} path/ssh --subst-var base
      chmod +x ssh path/ssh
      echo "git.example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB" >known_hosts
      touch ssh_config

      git init -q src
      git -C src -c user.name=a -c user.email=a@example.com commit -q --allow-empty -m one
      git clone -q --bare src r.git
      head=$(git -C src rev-parse HEAD)

      ssh-agent -D -a "$sockets/agent" >/dev/null &
      agent=$!
      ${rust.claude-tools}/bin/ssh-filter --relay "$sockets/relay" --ssh "$base/ssh" --ssh-config "$base/ssh_config" \
        --zenity ${pkgs.coreutils}/bin/false --prompt-timeout 5 --known-hosts known_hosts \
        confirm "$sockets/filter" "$sockets/agent" claude-jail-check /repo >log &
      filter=$!

      for _ in $(seq 100); do
        [[ -S $sockets/agent && -S $sockets/relay ]] && break
        sleep 0.1
      done
      [[ -S $sockets/agent && -S $sockets/relay ]] || { echo "the agent or the relay did not start" >&2; exit 1; }

      export GIT_SSH_COMMAND=${packages.claude-git-ssh}/bin/claude-git-ssh GIT_SSH_VARIANT=ssh \
        CLAUDE_SSH_FETCH_SOCK=$sockets/relay PATH=$base/path:$PATH

      [[ $(git ls-remote git@git.example.com:r.git HEAD) == "$head"$'\t'HEAD ]] || { echo "ls-remote failed" >&2; exit 1; }
      git clone -q git@git.example.com:r.git copy
      [[ $(git -C copy rev-parse HEAD) == "$head" ]] || { echo "the clone has another HEAD" >&2; exit 1; }
      if git -C copy push -q origin HEAD:refs/heads/other; then
        echo "the push succeeded" >&2
        exit 1
      fi

      cat log
      [[ $(grep -c "^claude-jail-check relay git.example.com:22 r.git allowed$" log) == 2 ]] || { echo "the reads did not go through the relay" >&2; exit 1; }
      [[ $(grep -c "git-upload-pack 'r.git'$" relayed) == 2 ]] || { echo "the relay did not run the stub ssh for both reads" >&2; exit 1; }
      grep -q "^claude-jail-check relay git@git.example.com git-receive-pack_'r.git' refused$" log || { echo "the relay did not refuse the push" >&2; exit 1; }
      [[ $(<prompted) == "git@git.example.com git-receive-pack 'r.git'" ]] \
        || { echo "the push did not take the ssh on PATH alone: $(<prompted)" >&2; exit 1; }

      fail() { echo "$1" >&2; cat granted-log relayed prompted >&2; exit 1; }
      left() { tail -n 1 "$grant"; }
      branch=$(git -C src symbolic-ref --short HEAD)
      # Named after the unit, since the sessions of a task may create no branch.
      grant=$base/grants/claude-jail-granted
      # Its yes comes from a zenity, which needs a display.
      export DISPLAY=:0
      ${rust.claude-tools}/bin/ssh-filter --relay "$sockets/granted" --ssh "$base/ssh" --ssh-config "$base/ssh_config" \
        --zenity ${pkgs.coreutils}/bin/true --prompt-timeout 5 --known-hosts known_hosts --push-grant "$grant" --push-grant-owner \
        confirm "$sockets/granted-filter" "$sockets/agent" claude-jail-granted /repo >granted-log &
      granted=$!

      for _ in $(seq 100); do
        [[ -S $sockets/granted ]] && break
        sleep 0.1
      done
      [[ -S $sockets/granted ]] || fail "the relay with a grant did not start"

      export CLAUDE_SSH_FETCH_SOCK=$sockets/granted
      : >relayed
      : >prompted
      "$GIT_SSH_COMMAND" --push-grant away 10 git.example.com r.git "$branch" 2 || fail "the request was not approved"
      [[ $(left) == "git.example.com r.git $branch 2" ]] || fail "the grant differs from the request"

      git -C copy -c user.name=a -c user.email=a@example.com commit -q --allow-empty -m two
      git -C copy push -q --dry-run origin "HEAD:$branch" || fail "the dry run failed"
      [[ $(left) == *" 2" && $(git -C r.git rev-parse "$branch") == "$head" ]] || fail "the dry run counted or changed the branch"

      git -C copy push -q origin "HEAD:$branch" || fail "the granted push failed"
      [[ $(git -C r.git rev-parse "$branch") == $(git -C copy rev-parse HEAD) ]] || fail "the granted push did not arrive"
      [[ $(left) == *" 1" ]] || fail "the granted push was not counted"

      git -C r.git branch other "$head"
      git -C copy tag v1
      for ref in HEAD:refs/heads/other v1; do
        if git -C copy push -q origin "$ref" 2>said; then fail "the push of $ref succeeded"; fi
        grep -qx "away: not approved; /back ends this" said || fail "the push of $ref says: $(<said)"
      done
      [[ $(git -C r.git rev-parse other) == "$head" && -z $(git -C r.git tag) && $(left) == *" 1" ]] || fail "a refused push arrived or counted"
      [[ ! -s prompted ]] || fail "a push under the grant took the ssh on PATH"

      "$GIT_SSH_COMMAND" --push-grant revoke || fail "the revoke failed"
      if git -C copy push -q origin HEAD:refs/heads/other; then fail "the push after the revoke succeeded"; fi
      [[ $(<prompted) == "git@git.example.com git-receive-pack 'r.git'" ]] || fail "the push after the revoke did not take the ssh on PATH"

      : >prompted
      "$GIT_SSH_COMMAND" --push-grant attended 10 git.example.com r.git fresh new || fail "the attended request was not approved"
      git -C copy push -q origin HEAD:refs/heads/fresh || fail "the push that creates a branch failed"
      [[ $(git -C r.git rev-parse fresh) == $(git -C copy rev-parse HEAD) ]] || fail "the created branch did not arrive"
      [[ $(left) == "git.example.com r.git fresh 0" ]] || fail "the push that creates a branch was not counted"

      "$GIT_SSH_COMMAND" --push-grant attended 10 git.example.com r.git other new || fail "the attended grant was not replaced"
      if git -C copy push -q origin HEAD:refs/heads/other 2>said; then fail "a new entry approved the push to an existing branch"; fi
      grep -q "^not approved ahead: .*; repeat with CLAUDE_SSH_FETCH_SOCK= to ask the user$" said \
        || fail "the push to an existing branch says: $(<said)"
      [[ $(git -C r.git rev-parse other) == "$head" && $(left) == *" new" ]] || fail "the push to an existing branch arrived or counted"
      [[ ! -s prompted ]] || fail "a push to a listed repository took the ssh on PATH"

      if CLAUDE_SSH_FETCH_SOCK="" git -C copy push -q origin HEAD:refs/heads/other; then fail "the repeated push succeeded"; fi
      [[ $(<prompted) == "git@git.example.com git-receive-pack 'r.git'" ]] || fail "the repeated push did not take the ssh on PATH"

      kill "$filter" "$granted" "$agent"
      touch -- "$out"
    '';
  jail-unlock =
    let unlock = "/run/it's an unlock"; user = (host { } null { sshAgentUnlock = unlock; }).home-manager.users.alice; in
    popupProgram user "claude-unlock" "exec ${packages.claude-unlock}/bin/claude-unlock ${lib.escapeShellArg unlock}" "";
  # F5 finds the transcript only when the unit that the launcher names to the session is the one of Claude's pane.
  jail-copy =
    let
      # In place of the jail's unit, it takes the variables for the unit and starts a session with them.
      fakeSystemdRun = pkgs.writeShellScript "fake-systemd-run" ''
        while [[ $1 != -- ]]; do
          [[ $1 != -E ]] || export "$2"
          shift
        done

        transcript=$HOME/.claude/projects/repo/01234567-89ab-cdef-0123-456789abcdef.jsonl
        mkdir -p -- "''${transcript%/*}"
        jq -nc '{type: "assistant", message: {content: [{type: "text", text: "```sh\necho from the transcript\n```"}]}}' >"$transcript"
        jq -nc --arg transcript "$transcript" '{session_id: "01234567-89ab-cdef-0123-456789abcdef", transcript_path: $transcript}' \
          | CLAUDE_HANDOFF_LOOP_PID=$$ ${packages.claude-code-hooks}/bin/claude-task-session
        echo "the session has started"
        exec sleep 1000
      '';
      fakeSystemctl = pkgs.writeShellScript "fake-systemctl" ''[[ $* != *ActiveState* ]] || echo inactive'';
      config = pkgs.writeText "claude-jail.json" (builtins.toJSON (plainAlice.claude.internal.jailConfig // {
        systemdRun = "${fakeSystemdRun}";
        systemctl = "${fakeSystemctl}";
        hostExecMode = "off";
      }));
    in
    pkgs.runCommand "claude-jail-copy-checked" { nativeBuildInputs = [ packages.jail-tmux pkgs.jq pkgs.util-linux ]; } ''
      export HOME=$PWD/home XDG_RUNTIME_DIR=$PWD/run TERM=xterm-256color
      mkdir -p -m 700 -- "$HOME/repo/.git" "$XDG_RUNTIME_DIR"
      touch -- "$HOME/repo/.git/HEAD"
      mkfifo keys
      exec 3<>keys
      (cd -- "$HOME/repo" && exec script -qfec "stty cols 120 rows 40; exec ${rust.claude-tools}/bin/claude-jail ${config}" /dev/null) <keys >screen 2>&1 &

      shows() {
        for _ in {1..300}; do
          ! grep -aqF -- "$1" screen || return 0
          sleep 0.1
        done

        echo "the terminal does not show '$1' but: $(cat -v screen)" >&2
        exit 1
      }

      shows 'the session has started'
      printf '\e[15~' >&3
      shows 'echo from the transcript'
      touch -- "$out"
    '';
  gateway-offer = popupProgram alice "claude-offer" "exec ${packages.claude-gateway}/bin/claude-gateway offer" ''
    said=$(env -i HOME="$TMPDIR" TERM=tmux-256color "$program" 2>&1 </dev/null || true)
    [[ $said == *"needs a terminal"* ]] || { echo "$program says: $said" >&2; exit 1; }
  '';
  mem-sync-proxy = pkgs.runCommand "claude-mem-sync-proxy-checked" {
    nativeBuildInputs = [ pkgs.caddy ];
    CLAUDE_MEM_SYNC_PORT = memSyncPort;
    CLAUDE_MEM_SYNC_HUB_URL = "https://memory.example.com";
    CREDENTIALS_DIRECTORY = "/run/credentials/claude-mem-sync.service";
  } ''
    export HOME=$TMPDIR
    caddy validate --adapter caddyfile --config ${./modules/home/mem-sync.Caddyfile}
    grep -F 'tcp dport { ${toString fixture.claude.net.gitlabPort}, ${memSyncPort}, ${reviewPort} } meta skgid != ' \
      ${lib.last (lib.splitString " " fixture.systemd.services.claude-egress.serviceConfig.ExecStart)}
    touch -- "$out"
  '';
  gh-proxy = proxyCheck "gh-proxy" ''${./tools/gh-proxy.test.py} ${./modules/home/gh.Caddyfile} ${pkgs.writeText "claude-gh.json" (builtins.toJSON ghUnit)} \
      ${alice.claude.internal.jailConfig.hostRunBin}/gh'';
  github-proxy = proxyCheck "github-proxy" ''${./tools/github-proxy.test.py} ${./tools/gh-proxy.test.py} ${./modules/home/github-mcp.Caddyfile} \
      ${pkgs.writeText "claude-github-proxy.json" (builtins.toJSON github.services.claude-github-proxy.Service)}'';
  # Python would write the compiled module that the test loads beside it in the store.
  github-mcp-server = pkgs.runCommand "claude-github-mcp-server-checked" { nativeBuildInputs = [ pkgs.python3 ]; } ''
    python3 -uB ${./tools/github-mcp-server.test.py} ${./tools/gh-proxy.test.py} \
      ${pkgs.writeText "claude-github-server.json" (builtins.toJSON github.services."claude-github-server@".Service)} \
      ${./tools/claude-tools/github-mcp-filter/src/read-tools}
    touch -- "$out"
  '';
  mem-sync-device-id = pkgs.runCommand "claude-mem-device-id-checked" { nativeBuildInputs = [ pkgs.jq ]; } ''
    ${pkgs.bash}/bin/bash ${./tools/claude-mem-device-id.test.sh} ${lib.getExe (pkgs.callPackage ./pkgs/claude-mem-device-id.nix { })}
    touch -- "$out"
  '';
  mem-sync = pkgs.runCommand "claude-mem-sync-checked" { } ''
    ${lib.getExe packages.claude-mem-sync-test}
    touch -- "$out"
  '';
  # claude-task recognises Claude Code's agents screen by these texts.
  agents-screen-text = pkgs.runCommand "claude-agents-screen-text-checked" { } ''
    sed -n '/^const AGENTS_SCREEN/,/^];/s/^ *"\(.*\)",$/\1/p' ${./tools/claude-tools/claude-task/src/screen.rs} >texts
    [[ $(wc -l <texts) == 2 ]] || { echo "expected 2 texts in AGENTS_SCREEN" >&2; exit 1; }
    while IFS= read -r text; do
      grep -rqF -- "$text" ${alice.claude.package}/bin || { echo "Claude Code no longer holds: $text" >&2; exit 1; }
    done <texts
    touch "$out"
  '';
  # Only the drvPath, so the modules are checked together without building a system.
  modules =
    assert lib.assertMsg (lib.any (a: lib.hasInfix "claude.net differs" a.message) mismatchFailures)
      "a claude.net mismatch between NixOS and home-manager did not trip the \"differs\" assertion";
    assert lib.assertMsg (lib.all (name: alice.systemd.user.services.${name}.Service.TemporaryFileSystem == "/run:ro") [ "claude-gateway" "claude-gateway-watch" ]
      && alice.systemd.user.services.claude-gateway.Service.BindReadOnlyPaths == [ "-/run/systemd/resolve" "-/run/secrets/hetzner/inference-token" ]
      && alice.systemd.user.services.claude-gateway-watch.Service.BindReadOnlyPaths == [ "-%t/claude-tmux" "-%t/claude-task" "-/run/systemd/resolve" ])
      "the gateway or the watch unit sees more or less below /run than the resolver, the gateway's optional key file and the watch unit's tmux directories";
    assert lib.assertMsg (alice.claude.internal.jailConfig.gatewayDefault && !plain.home-manager.users.alice.claude.internal.jailConfig.gatewayDefault)
      "claude.gateway.default does not reach the launcher's configuration";
    assert lib.assertMsg ((phraseHome phraseFile { }).claude.internal.jailConfig.unlockPhraseFile == phraseFile
      && plainAlice.claude.internal.jailConfig.unlockPhraseFile == null)
      "claude.jail.unlockPhraseFile does not reach the launcher's configuration";
    assert lib.assertMsg (lib.all isPhraseCaseMet phraseCases)
      "the assertions on claude.jail.unlockPhraseFile do not fail as expected for: ${
        lib.concatMapStringsSep ", " (case: case.file) (lib.filter (case: !isPhraseCaseMet case) phraseCases)}";
    assert lib.assertMsg (lib.all followsOptions gatewayStates)
      "claude.gateway.watch and claude.gateway.stats do not switch exactly their units, timers, variables, F6, report and cleanup, in: ${
        lib.concatMapStringsSep ", " (state: "watch ${lib.boolToString state.watch} stats ${lib.boolToString state.stats}") (lib.filter (state: !followsOptions state) gatewayStates)}";
    assert lib.assertMsg (plainAlice.systemd.user.services.claude-gateway.Service == plainGatewayService)
      "the gateway unit differs from the plain one although everything is off";
    assert lib.assertMsg (hidesTokens alice [ "/run/agenix/claude-review-token" "/run/agenix/github-token" usagePush.tokenFile ]
      && hidesTokens watchHost.home-manager.users.alice [ usagePush.tokenFile ]
      && hidesTokens mismatchHost.home-manager.users.alice [ "/run/agenix/claude-review-token" "/run/agenix/github-token" ]
      && lib.all (unit: unit.StateDirectoryMode == "0700" && unit.BindPaths == plainGatewayService.BindPaths)
        (map (name: alice.systemd.user.services.${name}.Service) [ "claude-gateway" "claude-gateway-watch" ])
      && alice.systemd.user.services.claude-gateway.Service.StateDirectory == "claude-gateway-usage"
      && alice.systemd.user.services.claude-gateway-watch.Service.StateDirectory == "claude-gateway-usage claude-gateway-report claude-gateway-limits"
      && statsAlice.systemd.user.services.claude-gateway.Service.InaccessiblePaths == plainGatewayService.InaccessiblePaths)
      "the gateway or the watch unit hides other token files than those of the usage service, the review relay and gh, or sees more or less of the statistics than it writes";
    assert lib.assertMsg (statsUnit.InaccessiblePaths == plainGatewayService.InaccessiblePaths ++ [ "-/run/agenix/claude-review-token" "-/run/agenix/github-token" "-/run/secrets/hetzner/inference-token" ]
      && statsAlice.systemd.user.services.claude-gateway-stats.Service.InaccessiblePaths == plainGatewayService.InaccessiblePaths
      && mismatchHost.home-manager.users.alice.systemd.user.services.claude-gateway-stats.Service.InaccessiblePaths
        == plainGatewayService.InaccessiblePaths ++ [ "-/run/agenix/claude-review-token" "-/run/agenix/github-token" "-/run/agenix/hetzner-token" ])
      "the statistics unit does not hide exactly the gateway's paths, less the push token, plus the Hetzner key file";
    assert lib.assertMsg (statsUnit.ProtectHome == "tmpfs"
      && !(statsUnit ? BindPaths) && statsUnit.TemporaryFileSystem == "/run:ro"
      && statsUnit.StateDirectory == "claude-gateway-usage claude-gateway-stats claude-gateway-report" && statsUnit.StateDirectoryMode == "0700"
      && statsUnit.BindReadOnlyPaths == [ "-%h/.claude/projects" "-%h/.claude/task-sessions" "-%h/.local/state/claude-task" "-/run/systemd/resolve" "-${usagePush.tokenFile}" ]
      && statsUnit.RestrictAddressFamilies == "AF_INET AF_INET6")
      "the statistics unit sees more or less than the statistics, the session names, the tasks, the resolver and the service's token, or may use unix sockets";
    assert lib.assertMsg (alice.systemd.user.services.claude-gateway.Service.ExecStart == plainGatewayService.ExecStart
      && lib.hasInfix " --bind 18318 -- " (toString mismatchHost.home-manager.users.alice.systemd.user.services.claude-gateway.Service.ExecStart)
      && toString alice.systemd.user.services.claude-gateway-watch.Service.ExecStart
        == "${confine "--connect 443 --connect 53 "} ${packages.claude-gateway}/bin/claude-gateway watch")
      "the gateway or the watch unit runs another command, or net-confine leaves it other ports";
    assert lib.assertMsg (toString statsUnit.ExecStart == "${confine "--connect 8443 --connect 53 "} ${packages.claude-gateway-stats}/bin/claude-gateway-stats tick"
        + " --usage %h/.local/state/claude-gateway-usage --state %h/.local/state/claude-gateway-stats --projects %h/.claude/projects --task-sessions %h/.claude/task-sessions --tasks %h/.local/state/claude-task"
        + " --prices ${packages.claude-prices} --report %h/.local/state/claude-gateway-report --url ${usagePush.url} --token-file ${usagePush.tokenFile}"
      && statsUnit.TimeoutStartSec == "5min"
      && lib.all (name: alice.systemd.user.timers.${name}.Timer == { OnActiveSec = "10s"; OnUnitInactiveSec = "5min"; }) [ "claude-gateway-stats" "claude-gateway-watch" ])
      "the statistics unit runs another command, or it or a timer has other times";
    assert lib.assertMsg (let unit = statsAlice.systemd.user.services.claude-gateway-stats.Service; in
      unit.BindReadOnlyPaths == [ "-%h/.claude/projects" "-%h/.claude/task-sessions" "-%h/.local/state/claude-task" "-/run/systemd/resolve" ] && !lib.hasInfix "--url" (toString unit.ExecStart)
      && lib.hasPrefix "${confine ""} ${packages.claude-gateway-stats}/bin/claude-gateway-stats tick " (toString unit.ExecStart))
      "the statistics unit reaches a service without claude.gateway.stats.push";
    assert lib.assertMsg (lib.any (a: lib.hasInfix "push needs claude.gateway.stats.enable" a.message) (lib.filter (a: !a.assertion) watchHost.assertions))
      "claude.gateway.stats.push without claude.gateway.stats.enable did not trip the assertion";
    assert lib.assertMsg (lib.all (need: lib.any (a: !a.assertion && lib.hasInfix "net-confine, which needs ${need}" a.message) unconfinableHost.assertions) [ "Linux 6.12" "Landlock" ])
      "an older kernel or security.lsm without landlock did not trip the assertions for net-confine";
    assert lib.assertMsg (usageHubHost.services.claude-usage-hub.package == packages.claude-usage-hub)
      "nixosModules.usage-hub does not run this flake's claude-usage-hub";
    assert lib.assertMsg ((plainAlice.programs.claude-code.context.src or null) == ./profile/instructions.md
      && plainAlice.programs.claude-code.skills.limits == ./profile/skills/limits)
      "without a gateway report the instructions or the limits skill are not the original ones";
    assert lib.assertMsg (lib.all (mask: lib.elem mask fixture.systemd.services.claude-docker.serviceConfig.InaccessiblePaths) secretMasks)
      "the docker unit does not mask every secret directory, the core dumps and the journal";
    assert lib.assertMsg (lib.all (mask: lib.elem mask (lib.splitString " " alice.systemd.user.services.claude-gitlab-mcp.Service.InaccessiblePaths)) secretMasks)
      "the GitLab MCP unit does not mask every secret directory, the core dumps and the journal";
    assert lib.assertMsg (!(plainAlice.systemd.user.services ? claude-mem-sync) && !(plainAlice.home.activation ? claudeMemDeviceId))
      "without claude.memSync there is a sync unit or activation step";
    assert lib.assertMsg (alice.home.activation ? claudeMemDeviceId && memSyncUnit.LoadCredential == "token:/run/agenix/claude-mem-sync-token")
      "claude.memSync does not give the sync unit its token or leaves out the activation step";
    assert lib.assertMsg (lib.all (mask: lib.elem mask (lib.splitString " " memSyncUnit.InaccessiblePaths)) secretMasks)
      "the claude-mem sync unit does not mask every secret directory, the core dumps and the journal";
    assert lib.assertMsg (lib.elem memSyncPort (lib.splitString "," alice.claude.internal.jailConfig.forwardTcp)
      && lib.elem memSyncPort (lib.splitString "," (import ./lib/net.nix fixture.claude.net).userTcp))
      "claude.net.memSyncPort is not in forwardTcp and userTcp";
    assert lib.assertMsg (alice.claude.internal.packages.claude-mem-marketplace.drvPath != plainAlice.claude.internal.packages.claude-mem-marketplace.drvPath)
      "claude.memSync does not change the claude-mem build";
    assert lib.assertMsg (let
        inherit (plainAlice.claude) internal settings;
        mentionsGh = lib.any (lib.hasInfix "claude-gh");
      in !(plainAlice.systemd.user.services ? claude-gh) && !internal.jailConfig.gh
        && internal.jailConfig.hostRunBin == "${internal.packages.host-run}/bin"
        && !lib.elem "Bash(gh *)" settings.permissions.allow && !lib.any (lib.hasPrefix "Bash(gh ") settings.permissions.deny
        && !mentionsGh settings.autoMode.environment)
      "without claude.gh there is a proxy unit, a bind, a wrapper, a permission or a note for the auto mode";
    assert lib.assertMsg (alice.claude.internal.jailConfig.gh && lib.elem "Bash(gh *)" alice.claude.settings.permissions.allow
      && lib.all (name: lib.elem "Bash(gh ${name} *)" alice.claude.settings.permissions.deny) [ "extension" "extensions" "ext" "copilot" "skill" "skills" ]
      && lib.any (lib.hasInfix "claude-gh") alice.claude.settings.autoMode.environment)
      "claude.gh does not switch on the bind, the permission, the denial of extensions, copilot and skills or the note for the auto mode";
    assert lib.assertMsg (ghUnit.LoadCredential == "token:/run/agenix/github-token" && !lib.any (lib.hasInfix "github-token") (lib.toList ghUnit.ExecStart ++ ghUnit.Environment)
      && ghUnit.StateDirectory == "claude-gh" && ghUnit.StateDirectoryMode == "0700" && ghUnit.UMask == "0077")
      "claude.gh does not give the proxy its token as a credential only, or its directory is open to others";
    assert lib.assertMsg (lib.all (unit: lib.all (mask: lib.elem mask (lib.splitString " " unit.InaccessiblePaths)) (secretMasks ++ [ "-/dev/pts" "-/nix/var/nix/daemon-socket" ])
        && unit.TemporaryFileSystem == "/run:ro" && unit.BindReadOnlyPaths == "-/run/systemd/resolve" && unit.ProtectHome == "tmpfs"
        && unit.ProtectControlGroups && unit.MemoryDenyWriteExecute) ([ ghUnit ] ++ map (service: service.Service) githubServices))
      "a unit of claude.gh or claude.githubMcp does not mask every secret directory, the core dumps, the journal, the terminals, the Nix daemon and the sockets below /run, or it can write control groups or executable memory";
    assert lib.assertMsg (alice.claude.internal.jailConfig.forwardTcp == plainAlice.claude.internal.jailConfig.forwardTcp)
      "claude.gh forwards another port into the jail";
    assert lib.assertMsg (!(plainAlice.systemd.user.services ? claude-github-proxy) && !(plainAlice.systemd.user.services ? "claude-github-server@")
      && !(plainAlice.systemd.user.sockets ? claude-github-server) && plainAlice.claude.internal.jailConfig.githubMcp == null)
      "without claude.githubMcp there is one of its units, or the launcher starts the filter";
    assert lib.assertMsg (githubEntries plainAlice == { servers = [ ]; permissions = [ ]; notes = 0; })
      "without claude.githubMcp there is an MCP entry, a permission or a note for the auto mode";
    assert lib.assertMsg (let inherit (githubAlice.claude.internal) packages jailConfig; in
      githubEntries githubAlice == {
        servers = [ { type = "stdio"; command = "${packages.claude-github}/bin/claude-github"; } ];
        permissions = [ "mcp__plugin_hm_github__*" ];
        notes = 2;
      } && jailConfig.hostRunBin == "${pkgs.symlinkJoin { name = "claude-session-bin"; paths = [ packages.host-run packages.claude-github ]; }}/bin")
      "claude.githubMcp does not switch on exactly its MCP entry, its permission, its notes for the auto mode and its client on the PATH of the session";
    assert lib.assertMsg (lib.hasSuffix "/bin/github-mcp-filter" githubAlice.claude.internal.jailConfig.githubMcp
      && githubAlice.claude.internal.jailConfig.forwardTcp == plainAlice.claude.internal.jailConfig.forwardTcp)
      "claude.githubMcp does not give the launcher the filter, or forwards another port into the jail";
    assert lib.assertMsg (lib.length (lib.filter (a: !a.assertion && lib.hasInfix "claude.gh.enable" a.message) (githubHome "/run/agenix/hetzner-token").assertions) == 1
      && lib.all (a: a.assertion) githubAlice.assertions)
      "claude.githubMcp together with claude.gh does not trip exactly its assertion, or trips one alone";
    assert lib.assertMsg (lib.all ({ Unit, Service, ... }: Unit.ConditionPathExists == "/run/agenix/github-mcp-token" && lib.hasSuffix "-check-token" Service.ExecCondition
        && Service.LoadCredential == "token:/run/agenix/github-mcp-token" && !lib.any (lib.hasInfix "github-mcp-token") (lib.toList Service.ExecStart ++ Service.Environment)
        && Service.UMask == "0077") githubServices)
      "a unit of claude.githubMcp starts without the check of its token, or gets it other than as a credential";
    assert lib.assertMsg (let inherit (github.services."claude-github-server@") Unit Service; in
      Unit.CollectMode == "inactive-or-failed" && Unit.X-SwitchMethod == "keep-old" && Service.LimitCORE == 1 && Service.StandardError == "journal"
        && Service.RestrictAddressFamilies == "AF_INET AF_INET6")
      "the GitHub MCP server leaves failed units behind, is restarted without its connection, can dump its token or writes its log to the session";
    assert lib.assertMsg (let proxy = github.services.claude-github-proxy.Service; in
      proxy.StateDirectory == "claude-github" && proxy.StateDirectoryMode == "0700" && proxy.LimitCORE == 0
        && github.sockets.claude-github-server.Socket == { ListenStream = "%t/claude-github-server.sock"; SocketMode = "0600"; Accept = true; MaxConnections = 32; })
      "a socket of claude.githubMcp is open to others, or its proxy can write a core dump";
    assert lib.assertMsg (githubAlice.systemd.user.services.claude-gateway.Service.InaccessiblePaths == plainGatewayService.InaccessiblePaths ++ [ "-/run/agenix/github-mcp-token" ])
      "the gateway can read the token of claude.githubMcp";
    assert lib.assertMsg (reviewRelayHost.services.claude-review-relay.package == packages.claude-review-relay)
      "nixosModules.review-relay does not run this flake's claude-review-relay";
    assert lib.assertMsg (!(plainAlice.systemd.user.services ? claude-review-tunnel) && !(lib.elem "CLAUDE_REVIEW" plainAlice.claude.jail.passEnv)
      && lib.all (name: plainAlice.claude.internal.packages.${name}.drvPath == packages.${name}.drvPath) [ "human-review" "design-review" ])
      "without claude.review there is a tunnel unit, CLAUDE_REVIEW passes into the jail or the review helpers differ";
    assert lib.assertMsg (lib.all (name: lib.hasInfix "\nREVIEW_HOST=''\nexport REVIEW_HOST\n" packages.${name}.script.text) [ "human-review" "design-review" ])
      "without claude.review a REVIEW_HOST of the environment reaches the review helpers";
    assert lib.assertMsg (lib.all (name: lib.all (line: lib.hasInfix "\n${line}\n" alice.claude.internal.packages.${name}.script.text)
        ([ "REVIEW_HOST=review.example.com" "REVIEW_PORT=${reviewPort}" ] ++ lib.optional (name == "design-review") "REVIEW_FRAME_HOST=review-frame.example.com"))
      [ "human-review" "design-review" ])
      "claude.review does not give both review helpers its hosts and port";
    assert lib.assertMsg (reviewUnit.LoadCredential == "token:/run/agenix/claude-review-token" && lib.hasInfix " --token-file %d/token " (toString reviewUnit.ExecStart))
      "claude.review does not give the tunnel unit its token as a credential";
    assert lib.assertMsg (lib.all (name: alice.systemd.user.services.${name}.Service.LimitCORE == 0)
        [ "claude-gateway" "claude-gateway-watch" "claude-gateway-stats" "claude-mem-sync" "claude-gitlab-mcp" "claude-review-tunnel" "claude-gh" ])
      "a unit that holds a token can write a core dump, which holds it";
    assert lib.assertMsg (lib.all (mask: lib.elem mask (lib.splitString " " reviewUnit.InaccessiblePaths)) secretMasks)
      "the review tunnel unit does not mask every secret directory, the core dumps and the journal";
    assert lib.assertMsg (lib.elem reviewPort (lib.splitString "," alice.claude.internal.jailConfig.forwardTcp)
      && lib.elem reviewPort (lib.splitString "," (import ./lib/net.nix fixture.claude.net).userTcp))
      "claude.net.reviewPort is not in forwardTcp and userTcp";
    assert lib.assertMsg (lib.naturalSort alice.claude.internal.jailConfig.passEnv == [ "CLAUDE_MAIN_EDITS" "CLAUDE_REVIEW" ])
      "claude.review does not add exactly CLAUDE_REVIEW to the variables the profile passes into the jail";
    assert lib.assertMsg (alice.claude.net.ideMcp != { } && lib.all (ide: lib.all (mask: lib.elem mask alice.systemd.user.services."claude-mcp-${ide}".Service.InaccessiblePaths) (secretMasks ++ [ "-%t" "-%h/.local/state" ])) (lib.attrNames alice.claude.net.ideMcp)
      && alice.systemd.user.services.agent-sweep.Service.InaccessiblePaths == "-/nix/var/nix/daemon-socket -/dev/pts -/var/lib/systemd/coredump -/var/log/journal")
      "an IDE MCP filter unit does not mask every secret directory, the core dumps, the journal, the runtime directory and the state directory, or agent-sweep not the core dumps and the journal";
    assert lib.assertMsg (managedSettings == {
      modelPricing.overrides = {
        "zai-org/GLM-5.3" = { input = 0.63; cacheRead = 0.158; cacheWrite = 0.63; output = 2.52; };
        "zai-org/GLM-5.3-Flash" = { input = 0.10; cacheRead = 0.025; cacheWrite = 0.10; output = 0.40; };
        "Aleph-Alpha/Bienenelfe-1" = { input = 0.07; cacheRead = 0.018; cacheWrite = 0.07; output = 0.28; };
        "Qwen/Qwen4-35B-A3B" = { input = 0.055; cacheRead = 0.010; cacheWrite = 0.055; output = 0.33; };
      };
    })
      "managed-settings.json does not hold exactly the Hetzner modelPricing overrides";
    assert lib.assertMsg (!(plain.environment.etc ? "claude-code/managed-settings.json"))
      "managed-settings.json exists although no user sets claude.hetzner.keyFile";
    assert lib.assertMsg (lib.all (preset: lib.attrNames preset.agents == lib.attrNames alice.programs.claude-code.agents) (lib.attrValues routing))
      "a preset in profile/routing.nix lacks a route for an agent of the profile, or routes an agent the profile does not have";
    assert lib.assertMsg (lib.all (model: hetznerModels ? ${model}) (map (route: route.model) hetznerRoutes
      ++ [ routing.hetzner.background routing.hetzner.observer routing.hetzner.observerSmart routing.hetzner.classifier ]
      ++ modelVars presets.hetzner.env))
      "a hetzner route or model variable names a model lib/hetzner.nix does not list";
    assert lib.assertMsg (lib.all (route: lib.elem route.effort hetznerModels.${route.model}.efforts) hetznerRoutes)
      "a hetzner route sets an effort its model does not support";
    assert lib.assertMsg (lib.hasInfix "- name: \"${routing.hetzner.classifier}\"" (builtins.readFile ./tools/gateway.sh))
      "the thinking rule in tools/gateway.sh does not name the classifier model of profile/routing.nix";
    assert lib.assertMsg (!lib.any (text: lib.any (line: builtins.match "(model|effort):.*" line != null) (frontmatter text)) (lib.attrValues alice.programs.claude-code.agents))
      "an agent file names a model or an effort";
    assert lib.assertMsg (lib.all hasFixedTools (lib.attrValues githubAlice.programs.claude-code.agents))
      "an agent has no fixed list of tools, or gets a GitHub tool";
    assert lib.assertMsg (modelVars alice.claude.settings.env == [ ] && modelVars alice.claude.jail.env == [ ])
      "a model variable is set outside the preset env";
    assert lib.assertMsg ((presets.hetzner.env.CLAUDE_CODE_AUTO_MODE_SERVER or null) == "0")
      "the hetzner preset env does not set CLAUDE_CODE_AUTO_MODE_SERVER=0";
    assert lib.assertMsg (lib.all (agent: lib.hasInfix agent (presets.hetzner.env.CLAUDE_ROUTING_NOTE or "")) [ "designer" "illustrator" "illustration-reviewer" ] && !(presets.anthropic.env ? CLAUDE_ROUTING_NOTE))
      "the hetzner preset env, and only it, does not name the agents whose model sees images";
    assert lib.assertMsg ((alice.claude.settings.env.DO_NOT_TRACK or null) == "1")
      "settings.env no longer sets DO_NOT_TRACK";
    assert lib.assertMsg (lib.elem "${alice.claude.internal.packages.claude-agent-view}" (lib.splitString ":" alice.claude.jail.env.CLAUDE_CODE_PLUGIN_DIRS))
      "the profile no longer loads the claude-agent-view mod";
    assert lib.assertMsg ((alice.claude.settings.idleCompaction or null) == false)
      "the profile no longer turns idle compaction off";
    assert lib.assertMsg ((alice.claude.settings.autoCompactWindow or null) == 1000000)
      "the profile no longer sets the largest auto-compact window";
    pkgs.writeText "claude-modules-toplevel-drv"
      (builtins.unsafeDiscardOutputDependency fixture.system.build.toplevel.drvPath);
}
