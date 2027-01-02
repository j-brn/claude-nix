# Usage report and service

[Usage report and statistics](../usage-report.md) and [Usage service](../usage-service.md) describe these features. The sandbox of the gateway's units is on [Gateway and model routing](gateway.md#sandbox-of-the-units).

## What every session can read

With `claude.gateway.watch.enable` or `claude.gateway.stats.enable` on, every session can read `~/.local/state/claude-gateway-report`.

| File | Written by | Holds |
| --- | --- | --- |
| `limits.txt` | `watch` | the accounts' emails, organization names, limits and reset grant ids |
| `stats.txt` | `stats` | emails, model, project and task names, task ids, token sums and estimated costs |

Where two accounts share an email, `stats.txt` also holds the organization. For an account without a unique label, it holds the name of its account file.

With `claude.gateway.stats.push`, `stats.txt` also covers the other machines and names them.

A project name spells out the path of the directory the session started in, cut to its last 60 characters.

## Reset offer

Reading the reports calls no provider. A jail cannot open or confirm the reset offer.

A jail with the gateway's key can use up the accounts' quota and so bring about the offer. Using a reset still takes your choice.

F6 runs `claude-gateway offer` on the host with your rights.

## What the usage service gets

With `claude.gateway.stats.push`, the service gets for each day the account labels (usually the email), models, project names, token counts, call counts and estimated costs, and the task ids and sums per task. It also gets the ids and names of all named tasks of the machine, up to 1000, including removed tasks and tasks without counted calls. With `watch` on too, it also gets the account labels with their limit names, percentages and reset times.

## Faked data

A jail chooses project names, since it can create directories under `~/.claude/projects`.

A session can send another session's id with its calls and so book its tokens on that session's project and task.

A jail that writes `~/.claude/task-sessions` chooses the task a session counts for. It can also use a task id of its own choice, up to 32 characters of `[a-z0-9-]`. The id then shows in `stats.txt` and, with `push`, at the service and possibly in the metrics. It can remove or spoil the records of other sessions.

The gateway cannot see the report directory. It writes `~/.local/state/claude-gateway` and `claude-gateway-usage`, so a compromised gateway can fake the usage data.

The names and numbers in the reports come from files the gateway writes, so a compromised one can still pass text to every session, account tokens included.

## Links under `~/.claude`

A jail can replace `~/.claude/projects` or `~/.claude/task-sessions` with a link, which systemd follows when it binds the path read-only into the statistics unit:

- This can bring any directory that you can read into the unit's view, the gateway's account tokens and the GitHub token of `claude.gh.tokenFile` or `claude.githubMcp.tokenFile` included, since the masks go by path.
- The program takes only names from there, so the contents of files are exposed only when the unit is compromised.
- A directory behind such a link that holds a `<session id>.jsonl` of a recorded session gives its name to the report. Under `task-sessions` the file is named `<session id>` and the directory's name must have the form of a task id. No content is read.
- A link loop at either path can make that bind fail, which stops the statistics unit, push included, until the link is removed.

## Usage service

A compromised machine can write only its own days, task sums and task names, and can read every machine's daily totals. It can also report false limits for any account, since the newest report wins.

A compromised service sees the tokens presented to it. It can send a machine false days of the others, and false days of the machine itself where that has none, as after a reinstall.

A compromised service or other machine can put text of its choice into account names in the report every session reads.

Machines check what they download and only display it. The reset offer uses only its own requests to the provider.

The metrics listener needs no token and shows account emails, machine names, project names, and task names and ids.

A machine with a token can push the models, projects and tasks of other machines into `(other)` by uploading larger ones.
