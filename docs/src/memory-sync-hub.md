# Memory sync hub

The hub is the server side of [memory sync](memory-sync.md). `packages.x86_64-linux.claude-mem-sync-hub` is built from the same claude-mem source as the client. Another flake can build it from the source tree with its own nixpkgs: `pkgs.callPackage "${claude-nix}/pkgs/claude-mem-sync-hub" { }`.

The hub and its backups hold observations and summaries in plain text; see [Security of memory sync](security/memory-sync.md).

## Variables

| Variable | Value |
| --- | --- |
| `DATABASE_URL` | Postgres URL without a password. TLS is required and the certificate must match its host. |
| `PGPASSWORD` | Postgres password. |
| `DATABASE_CA_FILE` | CA that signed the Postgres certificate. |
| `HOST` | `127.0.0.1` or `0.0.0.0`. |
| `PORT` | Port to listen on. |
| `SYNC_TOKEN_SHA256` | Lowercase hex SHA-256 hashes of the machines' tokens, separated by spaces or commas. |
| `CMEM_INTERNAL_PROJECTOR_SECRET` | At least 32 printable ASCII characters without spaces. |
| `AUTH_CACHE_TTL_SECONDS` | Optional, 60 to 3600, default 900: how long the hub caches a token it has accepted. |

Make a token for each machine and print its hash, here for `laptop`:

```sh
(umask 077; nix run nixpkgs#openssl -- rand -hex 32 > laptop.token)
tr -d '\n' < laptop.token | sha256sum | cut -d' ' -f1
```

Store the token as the secret that `claude.memSync.tokenFile` names on that machine, and delete `laptop.token`. `SYNC_TOKEN_SHA256` hashes each token without its trailing newline, which the proxy strips.

## Ingress

The ingress must forward only `/v1/sync/ops`, `/v1/sync/changes` and `/v1/sync/status`. `/health`, which queries the database without authentication, and `/internal/v1/*` are on the same port.

The proxy sends the hub's `host:port` as `Host`.

## Reset

`claude-mem-sync-hub reset`, run beside the hub with `PORT` and `CMEM_INTERNAL_PROJECTOR_SECRET`, starts the log over. Every machine then [uploads its entries again](memory-sync.md#after-a-hub-reset).

## Live test

On the host, this syncs a few entries both ways through the real hub with temporary databases:

```sh
nix run .#claude-mem-sync-test -- live <hub-url> <token-file>
```

Do not run it on two machines at once.

It prints what stays on the hub. In all, it leaves this behind:

- On the hub: two fixed test devices, six deletion records, and 12 log operations per run that contain the text of the test entries.
- On each syncing machine: two empty sessions.

It uses `/tmp/claude-mem-sync-test` and the ports 18611 and 18612. Any local process can use the token through these ports while it runs. Its workers run in a bubblewrap sandbox without access to your home directory or the token.

When the run is killed hard, its processes end with it, but `/tmp/claude-mem-sync-test` stays. Remove it before the next run.
