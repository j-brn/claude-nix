# Security of GitHub over MCP

This page covers the [GitHub tools of sessions](../github-mcp.md), which are off unless you set `claude.githubMcp.enable`.

## What to do first

- Create the token with exactly the [permissions of the setup](../github-mcp.md#create-the-token). The services refuse other kinds of tokens, but cannot check permissions or repositories.
- Select only the repositories that sessions need.
- Keep the token file out of every path the jail can read. In such a path, a session can read the token itself.
- Protect important branches on GitHub.
- Read the whole host prompt, and deny it when you did not expect the request.

## What the filter and the proxy enforce

The jail never holds the token and reaches neither GitHub's server nor the proxy. It reaches only the filter of its session, on a socket. A launch is refused when the jail would see the proxy's socket.

The filter:

- takes only the tools [listed for sessions](../github-mcp.md#what-sessions-can-do), by exact name, and no other MCP method than those to set up, ping and list and call tools
- asks GitHub's server only for its tool list and for reads, and drops requests that the server sends
- checks the arguments of its own tools against fixed forms
- gives a child session no write tool and no approval ahead
- sends a merge or a workflow request only after your yes, given in a prompt or [ahead](../approvals.md)

The proxy passes only requests to `api.github.com` that read one pull request, commit, workflow, run or list of runs or jobs, that merge a pull request, or that run, rerun or cancel a workflow. It answers 403 to everything else. It adds the token and sets the headers itself. It does not check which repository a request names or what its body holds.

## What stays possible

### Injected text

Issues, comments, pull requests and logs are written by others. A session that follows instructions in them has one gate before a merge or a workflow run: your yes, in the prompt or [ahead](../approvals.md).

### Reads of every selected repository

Every session can read all repositories you selected for the token, private ones too, whatever project it runs in. It can send what it read over the internet. It can also put it into workflow inputs or the commit message of a merge, and it arrives on GitHub when you approve the request.

The download links that `actions_get` returns work without the token until they expire.

### Workflows

A workflow runs whatever the branch or tag holds at that moment, which can differ from the commit in the prompt. It runs with the repository's secrets. This holds for a run approved ahead too, for as long as the approval holds.

When a branch and a tag or another ref have similar names, the prompt may show the commit of the other one.

### The base of a merge

The base branch of a pull request can change between the filter's last read and the merge. The request pins only the head SHA. The base is compared by its name, so its commits can change until the merge.

### Agents of a repository

An agent that a repository brings in `.claude/agents` without a list of tools gets the GitHub tools too, and may use up an approval ahead. Check such files before you let a session use them.

### The token in GitHub's server

GitHub's MCP server holds the same token, which can write. Only its `--read-only` flag keeps it from writing. The server and the proxy have no limit on their outgoing connections, so a flaw in either could reach other addresses.

### Other processes

Every process of your user on the host can read the token file. It can also merge and run workflows through the proxy's socket, without a prompt.

Any program in a session's jail, such as a build script, can use the filter as the session does: read, raise a prompt, use what you approved ahead, and revoke an approval. A revoke needs no prompt and ends the refusals of an `away` approval.
