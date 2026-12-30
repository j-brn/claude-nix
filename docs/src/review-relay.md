# Review relay server

The relay is `services.claude-review-relay`, on a server of your own. It gives the [review pages](review-pages.md) of your machines a public address. [Review relay](security/review-relay.md) lists what it opens.

## Tokens

Make a token for each machine and print its hash, here for `laptop`:

```sh
(umask 077; nix run nixpkgs#openssl -- rand -hex 32 > laptop.token)
tr -d '\n' < laptop.token | sha256sum | cut -d' ' -f1
```

Store the token as the secret that `claude.review.tokenFile` names on that machine, and delete `laptop.token`. The hash covers the token without its newline.

To rotate a token:

1. Make a new one the same way.
2. Replace the secret and the hash.
3. Switch both hosts.
4. Run `systemctl --user restart claude-review-tunnel` on the machine.

To revoke a token, remove its hash and switch the server.

## Server

In the NixOS configuration of the server:

```nix
imports = [ inputs.claude-nix.nixosModules.review-relay ];
services.claude-review-relay = {
  enable = true;
  publicHost = "review.example.com";
  frameHost = "review-frame.example.com";
  shellPort = 8123;
  framePort = 8124;
  tunnelPort = 8125;
  tokenHashes.laptop = "<hash>";
};
```

The [NixOS options](reference/nixos.md#servicesclaude-review-relayenable) describe each setting.

## Reverse proxy

The three ports are plain HTTP on loopback. Put a reverse proxy in front of them that does the following:

- Serve both host names over TLS.
- Send `publicHost` to `shellPort`, behind a sign-in such as oauth2-proxy that admits only your accounts and returns to the full URL, query included.
- Send `/_tunnel/` of `publicHost` to `tunnelPort` without a sign-in, over HTTP/1.1 and with the `Connection` and `Upgrade` headers. Let these connections idle for more than 5 minutes.
- Send `frameHost` to `framePort` without a sign-in.
- Use long read timeouts and do not buffer responses.
- Accept request bodies of 4 MiB.
- Keep no access log for either host, since the URLs carry review tokens and frame labels.

[`pkgs/review-relay.nix`](https://github.com/j-brn/claude-nix/blob/main/pkgs/review-relay.nix) has an nginx configuration in its VM test, without the sign-in.
