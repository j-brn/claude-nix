# Review relay

With `claude.review.enable`, review pages are published through the relay. The sign-in at its reverse proxy and the review's token protect a review. The relay passes on only responses that carry the review's `Review-Id`, the tunnel connects only to ports of the docker range, and the relay holds hashes of the machine tokens, not the tokens.

[Review pages on another machine](../review-pages.md) describes the client side and [Review relay server](../review-relay.md) the server.

## Shared origin and frame host

All relayed reviews share one origin, separated only by path. A hostile session controls its container, so it can script that origin, reach other reviews open in the same browser and set cookies for the parent domain.

A hostile session can publish sandboxed pages on the frame host.

A frame URL needs no sign-in, only the label.

difit keeps comments with code snapshots in the `localStorage` of the shared origin, where they outlast the review.

## Trust in the relay and its tokens

The relay's host sees everything that passes and can forge it, verdicts included.

A stolen machine token allows the same as a hostile session until its hash is removed.

On the first sign-in the review token passes through the identity provider's redirect state.

After the relay restarts, and until the owner has dialled in again, another machine with a valid token that knows a review's id could register it.

## Keeping a review local

`claude.review.localOnly` and `CLAUDE_REVIEW=local` guard against accidents, not against a hostile session.

`claude.review.localOnly` compares paths:

- An entry inside a repository has no effect, and neither has one that goes through a symlink the jail cannot resolve.
- A linked worktree of a repository with a separate git directory is judged by its own path and that directory, not by the main worktree.
- A design review is judged by the directory the helper runs in, not by its content.
- Where git cannot read a repository that has a `.git`, any entry keeps the review local.

## Other sessions

A hostile session can block the relayed reviews of other sessions on its machine, by taking all 16 reviews or keeping the tunnel's control API busy. Those reviews then fall back to the local URL. Other machines are not affected.

## Reviews that stay published

A review whose deregistration is lost stays published until one of these happens:

- The tunnel tries its port and the connection is refused. It tries when a request arrives, or when all 16 reviews are taken and another one is registered.
- 24 hours pass after the last request or registration. The tunnel looks for such reviews every 10 minutes.

An open design page keeps sending requests, so the 24 hours start again with each of them.

A review also stays published in this way when a design review page ends by itself (after 24 hours without a publish or a verdict, in a crash or with a restart of the docker daemon) and its task runs no `design-review` command afterwards.

Until the registration ends, docker can give the port to another container, which then receives the review's requests, token included. The relay drops responses without the review's `Review-Id`.

## The tunnel on your machine

Only an nft rule protects port 18701 (`claude.net.reviewPort`) from other local users, because the bearer the jail uses is public in the Nix store. The rule is missing when `claude-egress` is stopped, its ruleset failed to load or the home module is used without the NixOS module, and then any local process can register a port of the docker range.

While `claude-review-tunnel` does not run, another local process can listen on that port.

The tunnel service is not egress-confined.
