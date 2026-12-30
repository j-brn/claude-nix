# Memory sync

claude-mem's observations and session summaries can be synced between machines through a self-hosted copy of claude-mem's sync hub. [Memory sync hub](memory-sync-hub.md) describes how to run it.

Every session can read all synced memories. While it runs, it can plant memories on all machines and change or delete the synced copies there; a machine's own database keeps its own entries. See [Security of memory sync](security/memory-sync.md).

## Setup

The sync is off by default. The client is then built without it and everything stays local. Turning it off again needs no migration and keeps the local database.

The sync needs the NixOS module, whose egress rule protects the proxy's port, [`claude.net.memSyncPort`](reference/nixos.md#claudenetmemsyncport) (18601 by default). Set the port in the NixOS configuration. Home Manager's NixOS module passes it on to Home Manager; with a standalone Home Manager, set the same value of `claude.net.memSyncPort` there too.

In the Home Manager configuration:

```nix
claude.memSync = {
  enable = true;
  hubUrl = "https://memory.example.com";
  tokenFile = "/run/agenix/claude-mem-sync-token";
  excludeProjects = [ "private-notes" ];
};
```

`hubUrl` must be an https URL. Never use a `tokenFile` path the jail can read.

See the reference for [`hubUrl`](reference/home-manager.md#claudememsynchuburl), [`tokenFile`](reference/home-manager.md#claudememsynctokenfile) and [`excludeProjects`](reference/home-manager.md#claudememsyncexcludeprojects).

The user service `claude-mem-sync` listens on host loopback and adds the token, which no jail sees.

The service reads the token only when it starts. If the file is missing at login, the service stays down until you start it. After you create or replace the token, run `systemctl --user restart claude-mem-sync`.

Without the service, sessions work as usual and entries stay queued. When the hub refuses the token, uploads pause. They are tried again about once an hour, at the next session start or when the status is read.

## What is synced

User prompts are never synced. Session titles and project renames are synced, and `excludeProjects` does not filter them.

To exclude another project:

1. End the running sessions. They keep the old list.
2. Add the project to `excludeProjects` and activate.

A batch already prepared for upload, at most 40 entries, still goes out. The project's other entries are no longer uploaded by sessions started after the activation. Entries uploaded earlier stay on the hub and on the other machines.

## Device id

Activation writes a random device id to `CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID` in `~/.claude-mem/settings.json` when the id is missing or there is no database.

After you restore a backup of the database or copy `~/.claude-mem` to another machine, empty this key and activate again before a session starts. Otherwise machines skip or collide with each other's entries.

On NixOS, switching to an unchanged configuration does not activate again:

| Installation | How to activate again |
| --- | --- |
| Home Manager's NixOS module | `sudo systemctl restart home-manager-<user>.service` (the unit also runs at every boot) |
| Standalone Home Manager | `home-manager switch` |

When `settings.json` is unusable (a symlink, invalid or empty JSON, over 16 MiB), activation only warns. Without a device id the sync stays off.

## Status

Run this in a session's shell. The host cannot, since each session runs its own worker in its own network namespace.

```sh
curl -s "http://127.0.0.1:$((37700 + UID % 100))/api/sync/status" | jq
```

The state is that of this session's worker.

| Field | Meaning |
| --- | --- |
| `{"configured":false}` | Built without sync, or no device id. |
| `pending.observations` | Observations waiting for upload. They include those of excluded projects, which stay there. |
| `pending.summaries` | Summaries waiting for upload. They include those of excluded projects, which stay there. |
| `pending.prompts` | Never reaches zero, ignore it. |
| `quarantine` | Entries taken out of the queue, with the latest reason. |
| `health.state` | `ok`, `failing` or `auth_paused`, with the cause in `health.message`. |
| `hub.reachable` | Checked by the request itself. |

## After a hub reset

A worker notices a reset at its next pull, every 30 s in an active session and every 5 min when idle. After an hour without activity, a worker stops pulling and notices a reset only at the next session start.

The worker queues its entries again and uploads them at the next new prompt or entry. Deletions, titles and renames sent before the reset are not sent again.

## Queueing entries again

Two kinds of entries are not uploaded:

- Quarantined entries. The hub or the client refused them.
- Entries that existed when claude-mem introduced its sync (database schema 47), since claude-mem marks them as sent.

The SQL below queues both kinds again. It can run beside running sessions. The upload follows at the next prompt or new entry, or at the next session start. Uploading an entry twice does no harm.

When a command prints "database is locked", it changed nothing and you can run it again.

> [!WARNING]
> Do not type the writing statements into an interactive sqlite3 shell. It carries on after an error, even with `-bail`, so the `DELETE` can run although the `UPDATE` failed, and the entries are then lost to the queue.

Type the two read-only queries into this shell:

```sh
nix shell nixpkgs#sqlite --command sqlite3 -readonly ~/.claude-mem/claude-mem.db
```

Count them:

```sql
SELECT 'quarantined' AS state,
  (SELECT count(*) FROM observations WHERE synced_at = -1) AS observations,
  (SELECT count(*) FROM session_summaries WHERE synced_at = -1) AS summaries
UNION ALL SELECT 'launch-excluded',
  (SELECT count(*) FROM observations WHERE synced_at > 0 AND origin_device_id IS NULL
    AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'observation')),
  (SELECT count(*) FROM session_summaries WHERE synced_at > 0 AND origin_device_id IS NULL
    AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'summary'));
```

Show the quarantine reasons:

```sql
SELECT kind, count(*) AS entries, iif(kind <> 'mutation' AND raw_body ->> '$.deleted', 'deletion: ', '') || reason AS reason
FROM sync_dead_letter GROUP BY 1, 3;
```

Queue the older entries, counted as `launch-excluded`:

```sh
nix shell nixpkgs#sqlite --command sqlite3 -bail -cmd '.timeout 10000' ~/.claude-mem/claude-mem.db <<'SQL'
BEGIN IMMEDIATE;
UPDATE observations SET synced_at = NULL WHERE synced_at > 0 AND origin_device_id IS NULL
  AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'observation');
UPDATE session_summaries SET synced_at = NULL WHERE synced_at > 0 AND origin_device_id IS NULL
  AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'summary');
DELETE FROM sync_launch_exclusions WHERE kind IN ('observation', 'summary');
COMMIT;
SQL
```

Queue the quarantined entries:

```sh
nix shell nixpkgs#sqlite --command sqlite3 -bail -cmd '.timeout 10000' ~/.claude-mem/claude-mem.db <<'SQL'
BEGIN IMMEDIATE;
UPDATE observations SET synced_at = NULL WHERE synced_at = -1;
UPDATE session_summaries SET synced_at = NULL WHERE synced_at = -1;
DELETE FROM sync_dead_letter WHERE kind IN ('observation', 'summary') AND raw_body ->> '$.deleted' IS NOT 1;
COMMIT;
SQL
```

This does not cure the reason for a quarantine. An entry is quarantined again when its content is invalid, or when the hub already holds its revision with other content, as after restoring an old database without a new device id.

Refused deletions, titles and renames are not sent again, so the quarantine count need not reach zero.
