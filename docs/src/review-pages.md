# Review pages on another machine

`/human-review` and the `design-review` helper show their pages at `http://<id>.localhost:<port>/?t=<token>` on this machine. A browser elsewhere reaches them through SSH or through a review relay.

## Over SSH

With the local URL, the helper also prints an `ssh -N -L <port>:127.0.0.1:<port> <host>` command.

1. Run the command on the machine with the browser.
2. Open the URL there unchanged.

`<host>` is this machine's hostname. Use the name under which you reach it.

## Through a review relay

A [relay on your own server](review-relay.md) gives the pages an HTTPS URL that works in any browser after a sign-in. The review's container stays on this machine, which connects out to the relay. The relay is off by default.

The relay's host can read every page it passes on and can forge a verdict; [Review relay](security/review-relay.md) lists what the relay opens.

The relay needs the NixOS module on this machine, whose egress rule protects the port [`claude.net.reviewPort`](reference/nixos.md#claudenetreviewport) (18701 by default). The port is on loopback, and the user service `claude-review-tunnel` takes registrations from the helpers on it. Set the port in the NixOS configuration. Home Manager's NixOS module passes it on to Home Manager; with a standalone Home Manager, set the same value of `claude.net.reviewPort` there too.

In the Home Manager configuration:

```nix
claude.review = {
  enable = true;
  url = "https://review.example.com";
  frameUrl = "https://review-frame.example.com";
  tokenFile = "/run/agenix/claude-review-token";
  localOnly = [ "/home/alice/Code/private" ];
};
```

`url` and `frameUrl` must be https URLs. Never use a `tokenFile` path the jail can read.

An entry of `localOnly` inside a repository has no effect, and an entry must name the real path, without symlinks. With a wrong entry the review goes through the relay without a message.

See the reference for [`url`](reference/home-manager.md#claudereviewurl), [`frameUrl`](reference/home-manager.md#claudereviewframeurl), [`tokenFile`](reference/home-manager.md#claudereviewtokenfile) and [`localOnly`](reference/home-manager.md#claudereviewlocalonly). [Review relay server](review-relay.md#tokens) shows how to make the token.

A design review is judged against `localOnly` by the directory the helper runs in, not by its task directory.

The service reads the token only when it starts. If the file is missing at login, the service stays down until you start it.

## Which URL a review gets

With the relay, the helper prints the URL `https://<publicHost>/<id>/?t=<token>` and no `ssh` command.

A review gets the local URL instead when `claude.review.localOnly` covers its directory or the relay does not answer, and the helper says so. It also gets the local URL, without that message, when the session was launched with `CLAUDE_REVIEW=local`.

A review started under `localOnly` or `CLAUDE_REVIEW=local` stays local as long as its container runs. A design page that went through the relay before is replaced by a new local page at the next publish.
