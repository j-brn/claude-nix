# Launch variables

Set these in the shell that starts `claude`.

| Variable | Values | Effect |
| --- | --- | --- |
| `CLAUDE_PRESET` | `anthropic` (default), `hetzner` | `hetzner` runs the session on Hetzner Inference API models. See [Gateway and Hetzner preset](gateway.md). |
| `CLAUDE_GATEWAY` | `1`, `0`, unset | `1` sends the `anthropic` preset through `claude-gateway`, which needs `claude-gateway login`. `0` does not. Unset follows [`claude.gateway.default`](reference/home-manager.md#claudegatewaydefault), off by default. |
| `CLAUDE_GPU` | `1` | Gives the jail the NVIDIA device nodes. The start fails when one is missing. |
| `CLAUDE_SSH_AGENT` | `confirm`, `auto`, `off` | Overrides [`claude.jail.sshAgentMode`](reference/home-manager.md#claudejailsshagentmode). |
| `CLAUDE_SSH_FETCH` | `relay`, `prompt` | Overrides [`claude.jail.sshFetchMode`](reference/home-manager.md#claudejailsshfetchmode). |
| `CLAUDE_HOST_EXEC` | `on`, `off` | Overrides [`claude.jail.hostExecMode`](reference/home-manager.md#claudejailhostexecmode). |
| `CLAUDE_PROMPT` | `terminal`, `dialog` | Overrides [`claude.jail.promptMode`](reference/home-manager.md#claudejailpromptmode). See [Sessions](sessions.md#dialog-mode). |
| `CLAUDE_REVIEW` | `local` | Keeps the session's [review pages](review-pages.md) on this machine when `claude.review.enable` is on. |

## Child sessions

Child sessions follow these variables of the `claude-meta` launch:

- `CLAUDE_PRESET`, unless a launch entry names a preset, which then applies to that session
- `CLAUDE_GATEWAY`
- `CLAUDE_GPU`
- `CLAUDE_SSH_AGENT`, where `confirm` becomes `auto`
- `CLAUDE_SSH_FETCH`
- `CLAUDE_REVIEW`

They never get `host-run`: the launcher sets `CLAUDE_HOST_EXEC=off` for them.
