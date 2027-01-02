# Away runs

An away run works on while you are gone. `/away` and `/back` are skills of the [profile](profile.md) for a `claude` or `claude-meta` session.

## Start and end

`/away [<duration>|until <time>] [<extra work>]` runs in a session in `auto` mode. It checks the machine, asks every open question, has pushes, host commands, jobs, launches, merges and workflow runs [approved ahead](approvals.md), and restarts the session to work without you. There are at most four host prompts for the approvals. Leave once it says "You can leave now".

`/back` ends that run, revokes the approvals, reports what was done and what was held, and asks what is open.

## While you are away

What an approval lists runs without a prompt. `/away` sends its requests in [`away` mode](approvals.md#modes), also those without entries, so that the host refuses the rest.

| Approval | What is refused |
| --- | --- |
| Pushes | Every other SSH login of the session or task, apart from reads through the git relay. |
| Host commands and jobs | Every other `host-run` and every other `jail-job start` of the session or task. |
| Launches, in a meta session | Every other launch. |
| Merges and workflow runs, with [GitHub over MCP](github-mcp.md) | Every other merge and workflow run of the session, and every rerun and cancel. |

These refusals last until `/back` revokes the approvals or the session ends. The [deadline](approvals.md#modes) is the absence you give, or 12 h, plus 2 h, and at most 24 h.

With the profile, child sessions, and away runs once `/away` has restarted the session, refuse a command that would raise a permission dialog. When a usage limit or an outage stops a child session or an away run before it has set its recurring task, a hook starts it again after 15 minutes.

Read [the limits of approvals and away runs](security/away.md) before you leave one running.
