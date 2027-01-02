# Security of the GitHub CLI

This page covers [`gh` in sessions](../github.md), which is off unless you set `claude.gh.enable`.

## What to do first

- Create a fine-grained token with exactly the [permissions of the setup](../github.md#create-the-token), and without write access to Contents. The service refuses other kinds of tokens, but it cannot check the permissions.
- Select only the repositories that sessions need. Leave out repositories whose workflows can write contents, as described under [Workflows](#workflows).
- Keep the token file out of every path the jail can read. In such a path, a session can read the token itself.
- Protect important branches on GitHub.

## What the proxy enforces

The jail never holds the token. The user service `claude-gh` on the host adds it to requests that arrive on a socket. Sessions see the directory of the socket read-only, and only your user can open it. Web pages in a jailed browser cannot reach a socket.

With `claude.gateway.stats.enable`, a [link under `~/.claude`](usage.md#links-under-claude) can bring the token file into the view of the statistics unit; the token is exposed only when that unit is compromised as well.

What it does with a request depends on the host the request names:

- `api.github.com` and `uploads.github.com`: it passes on GET, HEAD, POST, PUT, PATCH and DELETE, and puts the token in place of whatever the session sent.
- `codeload.github.com`, `*.githubusercontent.com` and `*.blob.core.windows.net`: it passes on GET only, without the token, and removes `Authorization` and `Cookie`.
- Every other host: it passes nothing on and answers 404.

The proxy answers 404 to every other method, since a method such as TRACE asks a server to send the request back, token included.

The proxy connects only to the host the request names, on port 443, and checks its certificate. It does not follow redirects. It does not look at what a request does: with these methods, every path of the API and every GraphQL query passes. The permissions of the token are the only limit on what a session can do there.

## What stays possible

### Reads of every selected repository

Every session can read all repositories you selected for the token, private ones included, with their issues and run logs. This does not depend on the project the session runs in. It can also pass on what it read, for example in a comment in a public repository or over the internet.

### Writes without a prompt

Every session and every agent in it can write whatever the token covers, without a prompt. This is also true when a text steers it, such as an issue or a comment that somebody else wrote. The instructions for sessions and the [guard hook](guard-hooks.md) for delegated agents lower the risk of an accident. They do not stop a hostile session.

The host prompt for a push and the [approvals ahead](../approvals.md) do not cover `gh`. During an away run, only the session's instructions keep it from writing more than you ordered.

### Approvals in your name

A session can approve a pull request in your name. On somebody else's pull request, that can satisfy a required review and release an auto-merge that is already set.

### Changes to branches

A session can update the branch of a pull request without the host prompt for a push: the API call `PUT /repos/{owner}/{repo}/pulls/{number}/update-branch` merges the base branch into it.

A token with write access to Contents would go much further. A session could then change every unprotected branch over the API, past the push prompt.

### Workflows

Write access to Actions lets a session start existing workflows, approve the workflow runs of forks, and delete runs with their logs. New issues, comments and pull requests can start workflows too.

A workflow runs with a token of its own, not with yours. When that token has `contents: write`, a session can move a branch through the workflow without the push prompt. So leave repositories with such workflows out of the token.

The `permissions:` block of a workflow file, or of a job in it, says what that token may do. A workflow without such a block gets the default of the repository, which GitHub shows under Settings, Actions, General, Workflow permissions.

### Other processes on the host

Every process of your user on the host can use the socket, and with it all permissions of the token, without reading the token.

The service has no limit on its outgoing connections. Only its configuration keeps it to the hosts above, so a flaw in the proxy program could reach other addresses, your local network included. It could also reach abstract Unix sockets of the host, such as an X server's.
