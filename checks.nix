{ inputs, pkgs, lib, system, rust, packages }:
{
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
}
