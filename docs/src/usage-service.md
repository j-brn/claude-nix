# Usage service

The usage service stores the daily sums, task sums, task names and account limits of several machines, gives each machine the others' daily sums and serves metrics for Prometheus. It is `services.claude-usage-hub`. Each machine sends to it with [`claude.gateway.stats.push`](usage-report.md).

A compromised machine or service can give the others false data; see [Usage report and service](security/usage.md).

## Setup

1. Make a token for each machine and print its hash, here for `laptop`:

   ```sh
   (umask 077; nix run nixpkgs#openssl -- rand -hex 32 > laptop.token)
   tr -d '\n' < laptop.token | sha256sum | cut -d' ' -f1
   ```

2. Store the token as the secret that `claude.gateway.stats.push.tokenFile` names on that machine, and delete `laptop.token`. The hash covers the token without its newline.
3. In the NixOS configuration of the server:

   ```nix
   imports = [ inputs.claude-nix.nixosModules.usage-hub ];
   services.claude-usage-hub = {
     enable = true;
     port = 8123;
     metricsPort = 8124;
     tokenHashes.laptop = "<hash>";
   };
   ```

   [`tokenHashes`](reference/nixos.md#servicesclaude-usage-hubtokenhashes) says which machine names and tokens are allowed.

4. Put an HTTPS proxy in front of `port`. It has to accept request bodies of 1 MiB and must not redirect. The service speaks plain HTTP, on loopback unless [`listenAddress`](reference/nixos.md#servicesclaude-usage-hublistenaddress) says otherwise.

Machines and the service can be updated in either order. Task sums arrive once the service is updated.

## Metrics

`metricsAddress` and `metricsPort` are a second listener that serves `/metrics`, for Prometheus only. It needs no token and shows account emails, machine, project and task names, and task ids.

Per window, the metrics keep the 20 largest accounts of each machine, the 15 largest models, the 20 largest projects and the 30 largest tasks, and add up the rest as `(other)`. Models, projects and tasks are ranked over all machines.

The metrics count the directories below `~/.local/state/claude-task`, which are those of the meta orchestrators' sessions, as the one project `claude-task`. Child sessions count under the project of their repository. `stats.txt` does not combine these directories.

A calendar metric holds the tokens of each UTC day over 53 weeks, without cache reads.

## Backup

The service needs no backup for the sums: each machine uploads again the days of its own that are missing.

## Dashboard

This prints the path of the dashboard's JSON file, to import into Grafana:

```sh
nix build --no-link --print-out-paths github:j-brn/claude-nix#claude-usage-dashboard
```

The dashboard asks for the Prometheus data source through its `datasource` variable.

A calendar cell's tooltip has the amount, and its date is the Monday of the cell's week. "Data does not have a time field" there means that the usage service is not reachable.
