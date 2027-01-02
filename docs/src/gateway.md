# Gateway and Hetzner preset

`claude-gateway` is a model proxy, CLIProxyAPI, on host loopback. A jailed session that goes through the gateway starts it on demand.

You need it in these cases:

- to run sessions with accounts signed in to the gateway instead of the org login (`CLAUDE_GATEWAY=1` or [`claude.gateway.default`](reference/home-manager.md#claudegatewaydefault))
- for the Hetzner preset
- for the [usage report and statistics](usage-report.md)

[Launch variables](launch-variables.md) describes `CLAUDE_GATEWAY` and `CLAUDE_PRESET`. The gateway has [kernel requirements](getting-started.md).

Any session with the gateway's key can use every signed-in account by model name; see [Gateway and model routing](security/gateway.md).

## Signing in

```sh
claude-gateway login
```

The provider is `claude` by default.

A login writes the account file anew. Keys you set there by hand, such as `disabled`, are gone after a renewal.

## Commands

| Command | What it does |
| --- | --- |
| `claude-gateway login` | Signs the gateway in to a provider. Takes `claude` (the default), `codex`, `antigravity`, `kimi`, `kimi-ai` or `xai`. |
| `claude-gateway usage` | Prints account limits and the usage resets of Claude accounts. |
| `claude-gateway reset` | Takes `<account> [<grant>]`. Uses up one usage reset for good, after you confirm it in a terminal. |
| `claude-gateway key` | Creates the gateway's client key without a login. |

`<account>` is the account name that `usage` shows, or an email that only one account has.

`key` also replaces a key file that is malformed, a link, or has a second hard link. After it replaced the key of a running gateway, restart the gateway, or it refuses new sessions:

```sh
systemctl --user try-restart claude-gateway
```

[Usage report and statistics](usage-report.md) describes the `watch`, `offer` and `stats` commands.

## Hetzner preset

The `hetzner` preset runs a session on Hetzner Inference API models.

1. In the NixOS configuration:

   ```nix
   imports = [ inputs.claude-nix.nixosModules.default ];
   claude.enable = true;
   ```

2. In the Home Manager configuration:

   ```nix
   imports = [ inputs.claude-nix.homeModules.profile ];
   claude.enable = true;
   claude.hetzner.keyFile = "/run/agenix/hetzner-token";
   ```

   The file that [`claude.hetzner.keyFile`](reference/home-manager.md#claudehetznerkeyfile) names holds the Hetzner API token. Keep it under `/run`, or under `$HOME` outside every path the jail binds.

3. After switching, create the gateway key on the host and start a session:

   ```sh
   claude-gateway key
   CLAUDE_PRESET=hetzner claude
   ```

With the profile, a plan may propose this preset in two cases. Claude refused legitimate work of yours or is likely to, such as security work on your own sandbox. Or the work is simple and bulky and the limits of the Claude accounts are short. Everything the session reads goes to Hetzner, including the plan and, in a [cross-repository task](tasks.md), the other repositories of the task, which it can read. The plan names the preset and says so, as does every later question that offers it.

A session keeps its preset while it runs. Outside a meta session, the plan can only tell you to start a session with `CLAUDE_PRESET=hetzner`. [Cross-repository tasks](tasks.md#child-sessions) says when a plan proposes it for a child session.

When the token changes, restart the gateway with `systemctl --user try-restart claude-gateway`.
