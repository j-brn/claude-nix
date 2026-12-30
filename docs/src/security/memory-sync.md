# Security of memory sync

[Memory sync](../memory-sync.md) and [Memory sync hub](../memory-sync-hub.md) describe the setup.

## What to do

Let the hub's ingress forward only the three sync paths, because the health and internal endpoints share its listener.

## What sessions can do with synced memories

Every session can read all synced memories, and while it runs it can plant or remap memories for all machines. Planted memories are loaded into later sessions on every machine.

A running session can also overwrite and delete the synced copies of other machines' memories on all machines, since the hub does not tie a device id to a token. A machine's own database keeps its own entries.

A running session can register made-up devices until the hub's limit of 64 is reached. The hub then refuses new machines until a reset.

## What is stored and filtered

The hub and its backups hold observations and summaries in plain text.

`excludeProjects` does not filter session titles and project renames.

## The sync proxy and its port

Only an nft rule protects the port, because the bearer the jail uses is public in the Nix store. The rule is missing when `claude-egress` is stopped, its ruleset failed to load or the home module is used without the NixOS module, and then any local process can read and write the synced memories.

The rule admits the jail group, not one user, so on a shared host every jail user reaches the proxy.

Another logged-in user can bind the port while the proxy is down, for example while the token file is missing. That process then receives the observations and summaries not yet uploaded and can answer with planted ones.

The sync proxy is not egress-confined.
