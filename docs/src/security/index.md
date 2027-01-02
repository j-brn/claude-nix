# Security limits

The jail narrows what a session can write. It does not control everything a host tool later does with those writes.

The pages of this chapter list, area by area, what the jail and the services around it do not prevent. Where there is something for you to do or avoid, the page starts with it.

## The limits that matter most

- Host tools run content that the jail wrote [with your rights](host-tools.md#host-tools-run-what-the-jail-wrote), and host `git status`, `diff` or `commit` in a repository the jail wrote to [can run jail code](git.md).
- With the git relay on, which is the default, any process in the jail can [read and send out every repository](network-ssh.md#what-a-session-can-do-with-your-ssh-keys-without-asking) that your SSH agent's keys can read on a listed host, without a prompt.
- An [approved `host-run` command](host-prompts.md) runs with your full rights, and an [approved login](network-ssh.md#ssh-agent) as another user is a full shell.
- When `nix.settings.trusted-users` names your user or one of its groups, for example `@wheel`, a session can make the Nix daemon [run a script as root outside the jail](host-tools.md#nix-daemon-gpu-and-graphify).
- Stopping `claude-egress` [removes all egress filtering](network-ssh.md#git-relay-and-egress-filter) from running jails, including the block on private addresses.
- With the GitLab MCP server, every jail can [read everything its token can read](gitlab.md), without a prompt.
- With [`gh` in sessions](github.md), every session can [read and write everything its token covers](github.md#what-stays-possible), without a prompt.
- With [GitHub over MCP](github-mcp.md), every session can [read every repository selected for the token](github-mcp.md#reads-of-every-selected-repository) without a prompt, and the prompt is the only gate for a merge or a workflow run.
- With memory sync, every session can read all synced memories, and a running one can [plant memories, and overwrite or delete the synced copies, for all machines](memory-sync.md).
- A [switch or deploy approved ahead](away.md) activates as root what its branch holds when it runs, including commits you have not read, and a push approval lets any jail it covers rewrite the approved branch.
- Every jail can [read the org login's token](gateway.md#accounts-and-model-routing) in `~/.claude/.credentials.json`.
- Opening the [F9 shell](sessions.md#the-f9-shell) can run code the jail left there with your rights, and so root where `sudo` asks for no password.

## Pages

| Page | Covers |
| --- | --- |
| [Network and SSH](network-ssh.md) | git relay, egress filter, SSH agent, HTTPS fetches, containers and host services |
| [Unlocking](unlocking.md) | the unlock screen, the unlock phrase, F7 and the unlock program |
| [Loopback ports](loopback-ports.md) | forwarded ports, IDE access, the `ssh -L` command of a review page |
| [Git](git.md) | what host git can be made to run or read, what the read-only guards miss, unreviewed commits |
| [Persistence and host tools](host-tools.md) | what stays after a session, host tools, `agent-sweep`, Nix daemon, GPU |
| [Host prompts](host-prompts.md) | approved host commands, what a prompt shows and how it takes an answer |
| [Approvals ahead and away runs](away.md) | pushes, commands, jobs, launches, merges and workflow runs approved ahead |
| [Sessions and the host shell](sessions.md) | session lifetime, the F9 shell, copying with F5 and pasting images |
| [Jobs](jobs.md) | `jail-job` |
| [Cross-repository tasks](tasks.md) | `claude-meta` and child sessions |
| [Guard hooks](guard-hooks.md) | what the hooks do not catch |
| [Gateway and model routing](gateway.md) | `claude-gateway`, logins, sandbox of its units |
| [Usage report and service](usage.md) | the reports sessions can read, the reset offer, faked data, links under `~/.claude`, the usage service |
| [GitLab MCP server](gitlab.md) | the token's reach and the port |
| [GitHub CLI](github.md) | `gh` in sessions |
| [GitHub over MCP](github-mcp.md) | GitHub's API as MCP tools, with a prompt for writes |
| [Memory sync](memory-sync.md) | synced memories and the hub |
| [Review relay](review-relay.md) | published review pages |
