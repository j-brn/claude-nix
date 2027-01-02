# GitHub over MCP

With [`claude.githubMcp.enable`](reference/home-manager.md#claudegithubmcpenable), jailed sessions get GitHub's API as the tools of an MCP server named `github`. They read issues, pull requests and workflow runs without a prompt. Each merge and each change to a workflow run waits for your yes in a host prompt, unless you [approved it ahead](approvals.md).

The token stays on the host. A filter that runs on the host for each session takes the calls. It passes reads on to GitHub's MCP server, which runs read-only, and sends merges and workflow requests itself through a proxy. Read the [security limits](security/github-mcp.md) before you switch it on.

It cannot be combined with [`gh` in sessions](github.md).

## What sessions can do

| Task | Tools | Prompt |
| --- | --- | --- |
| Read issues | `issue_read`, `list_issues`, `search_issues` | no |
| Read pull requests, with their diffs | `pull_request_read`, `list_pull_requests`, `search_pull_requests` | no |
| Read workflows, runs, jobs, logs and artifacts | `actions_list`, `actions_get`, `get_job_logs` | no |
| Wait for runs | `wait_for_run` | no |
| Merge a pull request | `merge_pull_request` | yes |
| Run a workflow on a branch or tag | `run_workflow` | yes |
| Rerun all or only the failed jobs of a run | `rerun_workflow_run` | yes |
| Cancel a run | `cancel_workflow_run` | yes |

There are no other tools. A session cannot comment, review, open or edit an issue or a pull request, or read a file of a repository on its own.

A child session of a [task](tasks.md) only reads and waits, and leaves a due merge or workflow run to the meta session. [Jobs](jobs.md) and the agents of the [profile](profile.md) get no GitHub tools.

With the profile, sessions are told to watch the CI of a push with `wait_for_run`, and to merge or run a workflow only when you ask for it.

`get_job_logs` returns the last 200 lines of each log, and at most 2000. `actions_get` can return a temporary download link to the logs of a run or to an artifact. Reading check runs with `pull_request_read` may fail with a fine-grained token.

`wait_for_run` takes a run ID or the full SHA of a pushed commit, and waits at most 25 minutes. With a SHA, it reports every run of that commit with its failed jobs. It gives up when no run appears within 2 minutes. A run with the status `waiting`, as for an approval, counts as running, so the wait can last its full time. A run that ended with `action_required` does not keep it going.

The branch or tag of a workflow run, and the base branch of a merge, may hold only letters, digits and `. _ @ + - /`. Names that GitHub could read as something else are refused: `HEAD`, a full SHA, a name that begins with `heads/`, `tags/`, `refs/` or `pull/`, and one that ends in an API path such as `/status`.

## The host prompt

The prompt names the session and what it asks to do, then lists:

| Request | What the prompt shows |
| --- | --- |
| Merge | repository, number, title, author, branch and fork, base branch, full head SHA, method, and the commit title and message that the session set |
| Workflow run | repository, workflow file, branch or tag, the commit it points to now, and every input |
| Rerun | repository, run, workflow, event, branch and fork, commit, and which jobs run again |
| Cancel | repository, run, workflow, event, branch and fork, commit |

Rows that start with `»` are values. Text such as a title, an input or a commit message is escaped to ASCII. A request whose text is over 16 KiB is refused without a prompt, and so is one while the session has another GitHub prompt open.

Without the terminal prompt, a dialog shows at most 35 rows. A longer request, such as a merge and a workflow run approved ahead together, is then refused. A dialog also stays open when the session cancels the call; a yes in it then does nothing.

After your yes to a merge, the filter reads the pull request again and sends nothing when its head or base changed. The request names the head SHA, so GitHub refuses it when the branch moves later.

A workflow run is not pinned to the commit in the prompt. It runs what the branch or tag holds when GitHub starts it.

Each request is sent once. When the answer gets lost, the session is told `outcome unknown`; look at GitHub before you let it try again.

## Create the token

The token is a fine-grained personal access token, one for each machine. [This link](https://github.com/settings/personal-access-tokens/new?name=claude-github&expires_in=90&contents=write&actions=write&statuses=read&issues=read&pull_requests=read) opens GitHub's form with the name, 90 days and the permissions filled in.

1. Choose the resource owner and the expiration date, as for the [token of `gh`](github.md#create-the-token).
2. Under "Repository access", choose "Only select repositories" and select the repositories that sessions may read, merge in and run workflows in.
3. Check that these are the repository permissions, and that there are no account or organization permissions:

   | Permission | Access |
   | --- | --- |
   | Metadata | Read |
   | Commit statuses | Read |
   | Issues | Read |
   | Pull requests | Read |
   | Actions | Read and write |
   | Contents | Read and write |

4. Put the token into a secret file that your user can read, as in [step 5 for `gh`](github.md#create-the-token).

Merging needs write access to Contents. It is not known whether a merge that changes workflow files needs a further permission.

## Switch it on

Add this to your Home Manager configuration and switch:

```nix
{
  claude.githubMcp = {
    enable = true;
    tokenFile = "/run/agenix/github-mcp-token";
  };
}
```

[`claude.githubMcp.tokenFile`](reference/home-manager.md#claudegithubmcptokenfile) is a path on the running system, not the token itself. Sessions that already run get the tools only after a new start.

## Check that it works

Start a new session. Ask it to list the pull requests of a private repository that you selected for the token, and to wait with `wait_for_run` for one of its finished runs. The first goes through GitHub's server, the second through the proxy, and the wait takes about 30 seconds.

On the host, `systemctl --user status claude-github-proxy claude-github-server.socket` shows both as `active`.

## When it does not work

- The session does not start and says `the GitHub filter did not start`. Read `journalctl --user -t claude-github-mcp` on the host, where the filter also logs its refusals, prompts and writes.
- The start is refused because the proxy socket `leads to a place that the jail sees`. `~/.local/state/claude-github` is then a symlink or lies in a directory that the jail gets.
- The tools that read are missing, and only `wait_for_run` and the write tools are there. GitHub's server did not start; the description of `wait_for_run` says why, and so does `journalctl --user -u 'claude-github-server@*'`. Correct the token file and reconnect `github` under `/mcp`. At most 32 sessions at a time get the tools that read.
- `wait_for_run` and the write tools report `the request failed`. Look at `systemctl --user status claude-github-proxy`. After you have corrected the token file, run `systemctl --user restart claude-github-proxy`.
- The same happens when your user manager sets `XDG_STATE_HOME` to another directory than `~/.local/state`. The tools do not work with that.

Neither service starts when the token file is missing, unreadable or does not hold exactly one fine-grained token, as for [`gh`](github.md#when-it-does-not-work). The answers of GitHub for an expired token, a repository that is not selected and a missing permission are listed there too.

## Renew the token

After you have replaced the token in the file, run this on the host:

```sh
systemctl --user restart claude-github-proxy
systemctl --user stop 'claude-github-server@*'
```

Running sessions start a new server at their next read and use the new token.
