# Gateway and model routing

[Gateway and Hetzner preset](../gateway.md) describes the commands. The reports on the gateway's accounts are on [Usage report and service](usage.md).

## What to do

- After changing the Hetzner key, run `systemctl --user try-restart claude-gateway`. The gateway keeps the key it saw when it started.
- After a failed `antigravity` login, revoke the app's access in the Google account. A compromised gateway may have caught that login's tokens, and you would see only the failed login (see [callback ports](#login-and-its-callback-ports)).
- With the NixOS module, if your host reserves ports of its own, set `net.ipv4.ip_local_reserved_ports` to one value with `lib.mkForce` that keeps 51121 and 54545. Otherwise the protection of the [callback ports](#login-and-its-callback-ports) is gone.

## Accounts and model routing

With `claude.gateway.default` on, every session without `CLAUDE_GATEWAY=0` gets the gateway's key file and shares the gateway's accounts.

The gateway does not keep providers apart. Any session with its key can use every signed-in account by model name, so a Hetzner session can reach Anthropic, and the reverse. Codex is also reachable through routes that take no model name, which send the session's data to that provider.

Claude model names go only to Claude accounts, with two exceptions:

- `claude-fable-5-dd-<reversed id>` is decoded to the model it encodes.
- Codex's realtime route accepts any name that contains `realtime-preview`.

`claude-gateway reset` and `offer` run on the host only, but every jail, also of a gateway or Hetzner session, can read the org login's token in `~/.claude/.credentials.json` and could call the same endpoint. The usage and reset endpoints are undocumented and can change.

Under the Hetzner preset a small model judges auto mode permissions, through an undocumented variable that an update may drop.

A session started without the jail launcher gets no preset variables, so no pinned models or routes.

## Login and its callback ports

`claude-gateway login` runs the provider tool on the host, outside the gateway's sandbox, in a private directory that the gateway does not see. Of what the tool writes there, only the new account file goes into the gateway's directory. `login` prints the tool's output without filtering control characters.

With the NixOS module, a compromised gateway cannot take the callback port of a login, 54545 for `claude` and 51121 for `antigravity`, on IPv4 or IPv6, and cannot connect to it. `net-confine` allows it neither, and the module reserves both ports, so a `listen` without a bind does not get them.

Without that reservation it can take the port with a `listen` without a bind. A Claude login uses PKCE, so a gateway that takes the port cannot redeem the code. The `antigravity` login has no such verifier. A compromised gateway that catches its redirect, also on the IPv6 loopback where the login does not listen, gets that Google account's tokens, and you see only a failed login. The other providers use device flows without a callback.

## A compromised gateway

A compromised gateway can delete, replace or add account files, and can make `login` and `key` fail.

It writes the answers of the models, so it can make a session write project files that host tools run later, or ask for a `host-run`.

`claude-gateway usage`, `offer` and `reset` follow links among the account files, which the gateway writes. A token found that way goes only to `api.anthropic.com`. A FIFO among the account files makes these commands hang.

It can also [fake the usage data](usage.md#faked-data).

## Sandbox of the units

`claude-gateway` and its watch and statistics units start through `net-confine`, which limits TCP with Landlock and seccomp. On a kernel that cannot do this they do not start, and no option turns it off.

| Unit | May connect to | May bind |
| --- | --- | --- |
| Gateway | ports 443 and 53 | `claude.net.gatewayPort`; see the `listen` limit below |
| Watch | ports 443 and 53 | nothing; see the `listen` limit below |
| Statistics | the port of `claude.gateway.stats.push.url` and 53; no TCP without a push | nothing; see the `listen` limit below |

The limits of this confinement:

- The allowed ports are open on any address, also on loopback and in the LAN, since Landlock's port rules have no address.
- The units can send UDP to any address.
- A `listen` without a bind still takes any free port of the ephemeral range (32768-60999 by default), except 54545 and 51121 where the NixOS module reserves them.
- The units cannot send signals to processes outside or use their abstract unix sockets, but can still end your processes through `prlimit`, with a low limit on CPU time.

## Files and sockets the units see

Below `/run`, the gateway and the watch unit see only `/run/systemd/resolve`, the gateway also its Hetzner key file and the watch unit also the tmux socket directories.

The review relay's token (`claude.review.tokenFile`) and the GitHub token (`claude.gh.tokenFile` or `claude.githubMcp.tokenFile`) are also masked by path in all three units, the push token in the gateway and watch units. A token file outside `/run` that is created or replaced while the gateway runs may become readable to it.

The statistics unit sees `~/.claude/task-sessions` and all of `~/.local/state/claude-task` read-only, so the plans, briefs, reports and handoffs of every task are in the view of a unit that holds the push token. The program reads only names in the first and only the top-level symlinks in the second. The launcher sockets `<task>.sock` also lie in `~/.local/state/claude-task`. The statistics unit may not open unix sockets, so it cannot talk to a launcher. It can also be led elsewhere by [links under `~/.claude`](usage.md#links-under-claude).

If `/etc/resolv.conf` links to another directory below `/run`, such as `/run/NetworkManager`, the gateway and the watch unit cannot resolve names. The statistics unit has the same limit; without name resolution it cannot push.

The watch unit connects to the tmux sockets in `$XDG_RUNTIME_DIR/claude-tmux` and `claude-task/*` to show the notice. Whoever controls that unit can run commands with your rights through them, and so still get all of the tokens above; the port limits are no boundary for this unit.

A process that can create a socket in those directories gets the watch unit's connection. A jail cannot reach them.
