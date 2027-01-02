# Usage report and statistics

The report, the reset offer and the statistics concern the accounts and calls of [`claude-gateway`](gateway.md). All of them are off by default.

## Setup

1. In the Home Manager configuration:

   ```nix
   claude.gateway = {
     watch.enable = true;
     stats.enable = true;
     stats.push = {
       url = "https://usage.example.com";
       tokenFile = "/run/agenix/claude-usage-token";
     };
   };
   ```

2. After switching, run `systemctl --user try-restart claude-gateway`.
3. Start new sessions.

[`watch`](reference/home-manager.md#claudegatewaywatchenable) and [`stats`](reference/home-manager.md#claudegatewaystatsenable) work without each other. [`push`](reference/home-manager.md#claudegatewaystatspush) needs `stats.enable` and a [usage service](usage-service.md).

The timers run every 5 minutes, only while the gateway runs.

The state is in `~/.local/state/claude-gateway-{usage,stats,report,limits}`. systemd creates these below the user manager's `XDG_STATE_HOME`, so leave that at its default.

## Report

Every session can read the report in `claude-gateway-report`, which holds account emails among other things; see [Usage report and service](security/usage.md). With the profile, `/limits` in a session prints it without an approval.

`claude-gateway watch` reads the account limits once and writes the report, as the timer of `claude.gateway.watch.enable` does.

## Reset offer

The reset offer comes with `claude.gateway.watch.enable`.

Once every Claude account is at 90 % or more of a limit and a usage reset would help, the terminals of the sessions show a notice. It shows again every 5 minutes until you open the offer. After that it comes back when another limit reaches 90 % or the usable resets change. It stops by itself when the condition no longer holds.

F6 in a session's tmux opens the choice on the host, with the best reset preselected. `claude-gateway offer` in a host terminal does the same: it shows the usage resets that help now and uses the one you pick.

| Key | Action |
| --- | --- |
| Up, Down | Choose a reset. |
| Enter | Use the reset, after a second without a key. |
| Esc | Close. |

A used reset cannot be taken back.

The limits come from an undocumented endpoint. After an HTTP 429 the timer and F6 leave it alone for 30 minutes, so the report stays as it is and F6 offers nothing.

## Statistics

```sh
claude-gateway stats [today|7d|30d|all] [--by account|model|project]
```

This prints the token statistics, of 7 days by default. Without `--by` there is a table for each of the three, over all machines. When the range has task sums, a fourth table, `Tasks of this machine`, follows. Without `--by`, each table is cut to the 25 lines with the most tokens; one more line sums up the rest.

Only calls through the gateway count. Days are in UTC. Sums are by account, model and project, and also per meta task, subagents included. A SessionStart hook of [the profile](profile.md#hooks) records which task a session belongs to. `stats.txt` lists the tasks of this machine. A task's name is kept after the task's directory is gone.

A project is named after the session's directory under `~/.claude/projects`, which spells out its path, and a session can influence it.

Costs are estimates at API prices:

- Claude models and those of the [Hetzner preset](gateway.md#hetzner-preset) have prices.
- Cache writes of Claude models count at the 1-hour price, so their estimate is rather too high.
- Hetzner's list prices in EUR (`lib/hetzner.nix`) count as dollars without conversion, and its cache writes cost the input price. The estimate is therefore too low in dollars whenever a euro is worth more than a dollar.
- Days counted before the Hetzner models had prices may have no Hetzner cost.
- Tokens of unknown kind count at the input price.
- `?` means no known price.
- `>=` means a part has no known price and is not included.

## Several machines

With `push`, the token file is read at every run and holds the token on one line.

A machine keeps the days of at most 15 other machines. When it needs room, it removes one that the service no longer lists.

A machine reinstalled in the middle of a day replaces that day's larger total on the service with what it has counted since.

After you rename a machine in the service's `tokenHashes`, the other machines keep the copy under the old name and count those days twice. Remove `~/.local/state/claude-gateway-stats/rollup/peers/<old-name>` on each of them. If the old name stays in `tokenHashes`, the renamed machine also gets it back as another machine.
