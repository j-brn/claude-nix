# Checks of the modules, the profile and the jail's git access.
{ inputs, pkgs, lib, system, rust, packages }:
let
  hostWith = gateway: homeNet: hetznerKeyFile: jail: (inputs.nixpkgs.lib.nixosSystem {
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
          claude.gateway = let on = hetznerKeyFile != null; in lib.recursiveUpdate { default = on; stats.enable = on; watch.enable = on; } gateway;
          claude.memSync = lib.mkIf (hetznerKeyFile != null) { enable = true; hubUrl = "https://memory.example.com"; tokenFile = "/run/agenix/claude-mem-sync-token"; };
          claude.hetzner.keyFile = hetznerKeyFile;
          claude.jail = jail;
        };
      }
    ];
  }).config;
  host = hostWith { };
  httpsFetch = { "github.com" = [ "NixOS" "nix-community" ]; "git.example.org" = { except = [ "acme" "widgets/private" ]; }; };
  fixture = host { } "/run/secrets/hetzner/inference-token" { inherit httpsFetch; promptTimeout = 540; };
  gitSuffixFailures = lib.filter (a: !a.assertion) (host { } null { httpsFetch."git.example.org" = { except = [ "acme/x.git" ]; }; }).assertions;
  plain = host { } null { };
  # The relay serves only git.example.org of these: github.com appears with a port, a marker, another case or a bad key,
  # and git_lab.example.org is no host name the relay accepts.
  relayed = (hostWith { stats.enable = true; } { } null {
    httpsFetch = httpsFetch // { "git_lab.example.org" = [ "acme" ]; };
    knownHosts = [
      "[github.com]:2222,git.example.org,git_lab.example.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB"
      "@cert-authority github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB"
      "GitHub.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB"
      "github.com ssh-ed25519 not-base64"
    ];
  }).home-manager.users.alice.claude.internal.jailConfig;
  mismatchFailures = lib.filter (a: !a.assertion) (host { gatewayPort = 18318; } "/run/agenix/hetzner-token" { }).assertions;
  managedSettings = builtins.fromJSON fixture.environment.etc."claude-code/managed-settings.json".text;
  alice = fixture.home-manager.users.alice;
  inherit (alice.claude.jail) presets;
  plainAlice = plain.home-manager.users.alice;
  gatewayUnit = alice.systemd.user.services.claude-gateway;
  plainGatewayUnit = plainAlice.systemd.user.services.claude-gateway;
  memSyncPort = toString alice.claude.net.memSyncPort;
  memSyncUnit = alice.systemd.user.services.claude-mem-sync.Service;
  routing = import ./profile/routing.nix;
  hetznerModels = (import ./lib/hetzner.nix).models;
  hetznerRoutes = [ routing.hetzner.main routing.hetzner.subagentDefault ] ++ lib.attrValues routing.hetzner.agents;
  # Spelled out rather than imported from lib/secrets.nix, so that a mask dropped there fails the check.
  secretMasks = map (dir: "-/run/${dir}") [ "agenix" "agenix.d" "keys" "secrets" "secrets.d" "secrets-for-users" "secrets-for-users.d" ];
  modelVars = env: lib.attrValues (lib.filterAttrs (name: _: lib.hasSuffix "_MODEL" name) env);
  frontmatter = text: lib.splitString "\n" (lib.elemAt (lib.splitString "---\n" text) 1);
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
    grep -q 'claude-gateway/report' ${claude.context}
    grep -q 'after the 540 s prompt' ${claude.skills.overnight}/SKILL.md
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
    report=$HOME/.local/state/claude-gateway/report

    expect() {
      local got
      got=$("$run")
      [[ $got == "$1" ]] || { printf 'expected:\n%s\ngot:\n%s\n' "$1" "$got" >&2; exit 1; }
    }

    no_limits="There is no limits.txt: claude.gateway.watch.enable is off, or the file has not been written yet. On the host, claude-gateway usage prints the limits."
    no_stats="There is no stats/stats.txt: claude.gateway.stats.enable is off, or the file has not been written yet."
    expect "$no_limits"$'\n\n'"$no_stats"
    mkdir -p -- "$report/stats"
    echo limits >"$report/limits.txt"
    expect $'limits\n\n'"$no_stats"
    echo stats >"$report/stats/stats.txt"
    touch -d '-20 minutes' -- "$report/limits.txt"
    expect $'Warning: limits.txt is 20 minutes old.\nlimits\n\nstats'
    echo secret >"$TMPDIR/secret"
    ln -sf -- "$TMPDIR/secret" "$report/limits.txt"
    expect "$no_limits"$'\n\nstats'
    mv -- "$report/stats" "$TMPDIR/elsewhere"
    cp -- "$TMPDIR/secret" "$TMPDIR/elsewhere/stats.txt"
    ln -s -- "$TMPDIR/elsewhere" "$report/stats"
    expect "$no_limits"$'\n\n'"$no_stats"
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
        path=''${!#}
        path=''${path#"git-upload-pack '"}
        cd '@base@' && exec ${pkgs.git}/bin/git-upload-pack "''${path%"'"}"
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

      kill "$filter" "$agent"
      touch -- "$out"
    '';
  jail-unlock =
    let unlock = "/run/it's an unlock"; user = (host { } null { sshAgentUnlock = unlock; }).home-manager.users.alice; in
    popupProgram user "claude-unlock" "exec ${packages.claude-unlock}/bin/claude-unlock ${lib.escapeShellArg unlock}" "";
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
    grep -F 'tcp dport { ${toString fixture.claude.net.gitlabPort}, ${memSyncPort} } meta skgid != ' \
      ${lib.last (lib.splitString " " fixture.systemd.services.claude-egress.serviceConfig.ExecStart)}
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
  # Only the drvPath, so the modules are checked together without building a system.
  modules =
    assert lib.assertMsg (lib.any (a: lib.hasInfix "claude.net differs" a.message) mismatchFailures)
      "a claude.net mismatch between NixOS and home-manager did not trip the \"differs\" assertion";
    assert lib.assertMsg (fixture.home-manager.users.alice.systemd.user.services.claude-gateway.Service.BindReadOnlyPaths == "-/run/secrets/hetzner/inference-token")
      "claude.hetzner.keyFile did not give the gateway unit its optional bind";
    assert lib.assertMsg (alice.claude.internal.jailConfig.gatewayDefault && !plain.home-manager.users.alice.claude.internal.jailConfig.gatewayDefault)
      "claude.gateway.default does not reach the launcher's configuration";
    assert lib.assertMsg (lib.all (var: lib.elem var gatewayUnit.Service.Environment) [ "CLAUDE_GATEWAY_STATS=1" "CLAUDE_GATEWAY_WATCH=1" ])
      "claude.gateway.stats or claude.gateway.watch does not reach the gateway unit";
    assert lib.assertMsg (gatewayUnit.Unit.Wants == "claude-gateway-watch.timer"
      && lib.all (unit: unit.Unit.BindsTo == "claude-gateway.service") [ alice.systemd.user.timers.claude-gateway-watch alice.systemd.user.services.claude-gateway-watch ])
      "the gateway does not start the watch timer, or the watch outlives the gateway";
    assert lib.assertMsg (alice.claude.internal.jailConfig.gatewayReport && !(alice.home.activation ? claudeGatewayReport))
      "claude.gateway.watch does not bind the report into jails, or a switch still removes it";
    assert lib.assertMsg relayed.gatewayReport
      "claude.gateway.stats alone does not bind the report into jails";
    assert lib.assertMsg (!(plainAlice.systemd.user.services ? claude-gateway-watch) && !(plainAlice.systemd.user.timers ? claude-gateway-watch)
      && !(plainGatewayUnit.Unit ? Wants) && !lib.any (lib.hasPrefix "CLAUDE_GATEWAY_") (plainGatewayUnit.Service.Environment or [ ]))
      "without claude.gateway.stats and claude.gateway.watch there is a watch unit, a timer or a variable";
    assert lib.assertMsg (!plainAlice.claude.internal.jailConfig.gatewayReport && plainAlice.home.activation ? claudeGatewayReport)
      "without claude.gateway.stats and claude.gateway.watch the report is bound, or a switch leaves an old one";
    assert lib.assertMsg ((plainAlice.programs.claude-code.context.src or null) == ./profile/instructions.md
      && plainAlice.programs.claude-code.skills.limits == ./profile/skills/limits)
      "without a gateway report the instructions or the limits skill are not the original ones";
    assert lib.assertMsg (lib.all (mask: lib.elem mask fixture.systemd.services.claude-docker.serviceConfig.InaccessiblePaths) secretMasks)
      "the docker unit does not mask every secret directory";
    assert lib.assertMsg (lib.all (mask: lib.elem mask (lib.splitString " " alice.systemd.user.services.claude-gitlab-mcp.Service.InaccessiblePaths)) secretMasks)
      "the GitLab MCP unit does not mask every secret directory";
    assert lib.assertMsg (!(plainAlice.systemd.user.services ? claude-mem-sync) && !(plainAlice.home.activation ? claudeMemDeviceId))
      "without claude.memSync there is a sync unit or activation step";
    assert lib.assertMsg (alice.home.activation ? claudeMemDeviceId && memSyncUnit.LoadCredential == "token:/run/agenix/claude-mem-sync-token")
      "claude.memSync does not give the sync unit its token or leaves out the activation step";
    assert lib.assertMsg (lib.all (mask: lib.elem mask (lib.splitString " " memSyncUnit.InaccessiblePaths)) secretMasks)
      "the claude-mem sync unit does not mask every secret directory";
    assert lib.assertMsg (lib.elem memSyncPort (lib.splitString "," alice.claude.internal.jailConfig.forwardTcp)
      && lib.elem memSyncPort (lib.splitString "," (import ./lib/net.nix fixture.claude.net).userTcp))
      "claude.net.memSyncPort is not in forwardTcp and userTcp";
    assert lib.assertMsg (alice.claude.internal.packages.claude-mem-marketplace.drvPath != plainAlice.claude.internal.packages.claude-mem-marketplace.drvPath)
      "claude.memSync does not change the claude-mem build";
    assert lib.assertMsg (alice.claude.net.ideMcp != { } && lib.all (ide: lib.all (mask: lib.elem mask alice.systemd.user.services."claude-mcp-${ide}".Service.InaccessiblePaths) secretMasks) (lib.attrNames alice.claude.net.ideMcp))
      "an IDE MCP filter unit does not mask every secret directory";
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
    assert lib.assertMsg (modelVars alice.claude.settings.env == [ ] && modelVars alice.claude.jail.env == [ ])
      "a model variable is set outside the preset env";
    assert lib.assertMsg ((presets.hetzner.env.CLAUDE_CODE_AUTO_MODE_SERVER or null) == "0")
      "the hetzner preset env does not set CLAUDE_CODE_AUTO_MODE_SERVER=0";
    assert lib.assertMsg (lib.all (agent: lib.hasInfix agent (presets.hetzner.env.CLAUDE_ROUTING_NOTE or "")) [ "designer" "illustrator" "illustration-reviewer" ] && !(presets.anthropic.env ? CLAUDE_ROUTING_NOTE))
      "the hetzner preset env, and only it, does not name the agents whose model sees images";
    assert lib.assertMsg ((alice.claude.settings.env.DO_NOT_TRACK or null) == "1")
      "settings.env no longer sets DO_NOT_TRACK";
    assert lib.assertMsg ((alice.claude.settings.idleCompaction or null) == false)
      "the profile no longer turns idle compaction off";
    assert lib.assertMsg ((alice.claude.settings.autoCompactWindow or null) == 1000000)
      "the profile no longer sets the largest auto-compact window";
    pkgs.writeText "claude-modules-toplevel-drv"
      (builtins.unsafeDiscardOutputDependency fixture.system.build.toplevel.drvPath);
}
