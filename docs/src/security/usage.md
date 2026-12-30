# Usage report and service

[Usage report and statistics](../usage-report.md) and [Usage service](../usage-service.md) describe these features. The sandbox of the gateway's units is on [Gateway and model routing](gateway.md#sandbox-of-the-units).

## What every session can read

With `claude.gateway.watch.enable` or `claude.gateway.stats.enable` on, every session can read `~/.local/state/claude-gateway-report`.

| File | Written by | Holds |
| --- | --- | --- |
| `limits.txt` | `watch` | the accounts' emails, organization names, limits and reset grant ids |
| `stats.txt` | `stats` | emails, model and project names, token sums and estimated costs; where two accounts share an email, also the organization; for an account without a unique label, the name of its account file |

With `claude.gateway.stats.push`, `stats.txt` also covers the other machines and names them.

A project name spells out the path of the directory the session started in, cut to its last 60 characters.

## Reset offer

Reading the reports calls no provider. A jail cannot open or confirm the reset offer.

A jail with the gateway's key can use up the accounts' quota and so bring about the offer. Using a reset still takes your choice.

F6 runs `claude-gateway offer` on the host with your rights.

## What the usage service gets

With `claude.gateway.stats.push`, the service gets for each day the account labels (usually the email), models, project names, token counts, call counts and estimated costs. With `watch` on too, it also gets the account labels with their limit names, percentages and reset times.

## Faked data

A jail chooses project names, since it can create directories under `~/.claude/projects`.

A session can send another session's id with its calls and so book its tokens on that session's project.

A jail can replace `~/.claude/projects` with a link, which the statistics unit follows. A directory there that holds a `<session id>.jsonl` of a recorded session then gives its name to the report. No content is read.

The gateway cannot see the report directory. It writes `~/.local/state/claude-gateway` and `claude-gateway-usage`, so a compromised gateway can fake the usage data.

The names and numbers in the reports come from files the gateway writes, so a compromised one can still pass text to every session, account tokens included.

## Usage service

A compromised machine can write only its own days, but it can read every machine's totals. It can also report false limits for any account, since the newest report wins.

A compromised service sees the tokens presented to it. It can send a machine false days of the others, and false days of the machine itself where that has none, as after a reinstall.

A compromised service or other machine can put text of its choice into account names in the report every session reads.

Machines check what they download and only display it. The reset offer uses only its own requests to the provider.

The metrics listener needs no token and shows account emails and project names.
