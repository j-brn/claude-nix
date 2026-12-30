# GitLab MCP server

## What to do

Use a token with only `read_api`, preferably for one project or group.

## What a session can read

Every jail can read everything the token can read, without a prompt.

Issue, merge request and job content is untrusted and may carry secrets. A session steered by it can read all the token covers and send it out.

## The port

Only an nft rule protects the port, because the bearer is public in the Nix store. The rule is missing when `claude-egress` is stopped, its ruleset failed to load or the home module is used without the NixOS module, and then any local process can read GitLab.

The rule admits the jail group, not one user, so on a shared host every jail user reaches the same server.

The GitLab service is not egress-confined.
