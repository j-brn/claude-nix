# Network and SSH

## What a session can do with your SSH keys without asking

- Read, and send out, every repository your SSH agent's keys can read on a listed host. Any process in the jail can, through the git relay, which is on by default ([`claude.jail.sshFetchMode`](../reference/home-manager.md#claudejailsshfetchmode)). There is no prompt and no owner allowlist, only a journal line under `claude-ssh-agent`.
- List the agent's keys. With [`claude.jail.sshAgentUnlock`](../reference/home-manager.md#claudejailsshagentunlock) set, listing them while the agent holds none [can start that program](unlocking.md#who-can-raise-the-screen-or-the-notice).
- Get git signatures:
  - in `auto` SSH agent mode
  - in a child session, where `confirm` counts as `auto`
  - for 30 minutes with one key in one session, after you allowed that at a prompt
- Push, under a [push approval](away.md#push-approvals) you gave ahead.

Every other login that the SSH agent filter accepts asks you, and fails at once under an `away` push approval.

## Git relay and egress filter

The relayed ssh runs on the host, so it reaches listed hosts the jail cannot, such as hosts on a VPN or the LAN.

Stopping `claude-egress` deletes its nft table, which removes all egress filtering from running jails, including the block on private addresses.

## SSH agent

An approved login as another user is a full shell. Nothing sees or limits what runs there, and connection sharing lets one approval carry several sessions.

The filter refuses every request on a connection that OpenSSH marks as forwarded, and git signatures that `ssh` itself asks for, so agent forwarding from the jail does not work. A socket passed on with `ssh -R` still lists keys and raises login prompts. Another client, or `ssh -A` in a `docker build --ssh` step, is not caught and can still get signatures.

The check that a login as another user comes from `ssh` only keeps containers out, because a session can forge the process name.

Unlocking the agent's keys has its own limits, on [Unlocking](unlocking.md).

## HTTPS fetches

Fetches sent over HTTPS by `claude.jail.httpsFetch` rest on the web PKI instead of the pinned host key, and you no longer see them.

The `httpsFetch` rules match names by case, so an exception spelled differently from the remote URL is fetched over HTTPS.

## Containers and host services

Containers can reach greetd's socket under `/run`, and `/run/systemd/resolve.hook/` stays visible to them.

The docker, GitLab, claude-mem sync, review tunnel and IDE MCP filter services mask the system-wide agenix, `/run/keys` and sops-nix directories, the core dumps and the journal. `claude-gateway` sees almost nothing below `/run`. The IDE MCP filter also masks `~/.local/state` and `$XDG_RUNTIME_DIR`, where Home Manager's sops-nix and agenix modules put their secrets by default.

The masks that hide host sockets and secrets from `claude-docker` lapse when a service recreates its directory, until `claude-docker` restarts.

The masks of the core dumps and the journal name the usual paths only. The same files under a second path, such as the source of an impermanence bind mount or a mounted snapshot, stay readable to sessions.
