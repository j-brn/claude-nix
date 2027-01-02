# GitHub CLI

Choose `gh` when sessions should write issues and pull requests without a prompt, and [GitHub over MCP](github-mcp.md) when they should only read, apart from merges and workflow runs that you approve. The two exclude each other.

With [`claude.gh.enable`](reference/home-manager.md#claudeghenable), jailed sessions get the GitHub CLI `gh`. They read and write issues, pull requests and workflow runs on GitHub with it, without a prompt for each call.

The token stays on the host. `gh` in a session sends its requests to a socket, and the user service `claude-gh` on the host adds the token and passes them on to GitHub. The session cannot read the token, but it can use every permission the token has. Read the [security limits](security/github.md) before you switch it on.

## Create the token

The service takes only a fine-grained personal access token, which starts with `github_pat_`. A classic token covers every repository of the account, so the service refuses it.

1. On GitHub, open Settings, Developer settings, Personal access tokens, Fine-grained tokens, and generate a new token.
2. Choose the resource owner and an expiration date. If the owner is an organization, one of its administrators may have to approve the token before it works, or the organization may not allow fine-grained tokens at all.
3. Under "Repository access", choose "Only select repositories" and select the repositories that sessions may read and write. Leave out repositories with workflows that can write contents; the [security page](security/github.md#workflows) says why, and how to recognise them.
4. Set exactly these repository permissions and no account or organization permissions:

   | Permission | Access |
   | --- | --- |
   | Metadata | Read |
   | Contents | Read |
   | Commit statuses | Read |
   | Issues | Read and write |
   | Pull requests | Read and write |
   | Actions | Read and write |

5. Put the token into a secret file, for example with agenix or sops-nix. The file holds the token alone, on one line. The NixOS modules of both tools give a secret to root by default, so set its `owner` to your user. Keep the file where the tool puts it, below `/run`, since the jail can read most paths outside your home directory and `/run`.

Do not give the token write access to Contents. With it, a session could change branches and merge pull requests over the API, and the host prompt for a push would no longer protect your branches.

The service checks only the kind of the token. It cannot check its permissions or its repositories.

## Switch it on

Put this into your Home Manager configuration, which is `home-manager.users.alice` in the [example of Getting started](getting-started.md#configure-the-system), and switch:

```nix
{
  claude.gh = {
    enable = true;
    tokenFile = "/run/agenix/github-token";
  };
}
```

[`claude.gh.tokenFile`](reference/home-manager.md#claudeghtokenfile) is a path on the running system, not the token itself. Sessions that already run get `gh` only after a new start. [Jobs](jobs.md) never get it.

With the profile, the option also allows `gh` without a permission prompt and tells sessions how to use it. The agents a session delegates to may read with `gh`; a [guard hook](security/guard-hooks.md) stops their usual writing commands. It also stops GraphQL queries with `gh api graphql`, whose parameters cannot go into the URL, so these are left to the main session.

## Check that it works

Start a new session and ask for a private repository that you selected for the token:

```sh
! gh api repos/<owner>/<repo> --jq .full_name
```

It prints the name of the repository. Do not test with a public repository, since GitHub answers for those even when the token does not select them.

On the host, `systemctl --user status claude-gh` shows `active`.

## What works

| Task | State |
| --- | --- |
| Reading and writing through the API, as with `gh issue`, `gh pr` and `gh api` | The proxy passes the requests of these commands on. The permissions of the token decide what GitHub accepts. |
| Logs, artifacts and release files, as with `gh run view --log`, `gh run download` and `gh release download` | The proxy passes downloads from GitHub's storage hosts on, without the token. |
| `gh pr create` | Push the branch with git first. The push raises the usual host prompt, unless you [approved it ahead](approvals.md). |
| `gh run watch`, `gh run view` | Both work, without annotations. A fine-grained token cannot have the permission to read checks, so `gh run watch` names such tokens as not supported. |
| `gh pr checks`, `gh pr view` | Both ask GitHub for check results, for which a fine-grained token has no permission, so expect missing results or an error. If `gh pr view` fails, `gh pr view <n> --json title,body,comments` avoids the check results. `gh run list` shows the workflow runs. |
| `gh pr merge`, creating or changing a release | Refused by GitHub, since the token cannot write contents. |
| `gh repo clone`, `gh pr checkout` | These run git, which does not use the proxy. Over HTTPS, git has no token and cannot read a private repository. Clone it with git over SSH. |
| `gh config set`, `gh alias set`, `gh auth login`, `gh extension`, `gh copilot`, `gh skill` | Not available. The configuration of `gh` in a session is read-only, and the token in its environment is a placeholder. The profile denies `gh extension` and `gh copilot`, since both run downloaded code, and `gh skill`, since it can put foreign instructions into the repository, where later sessions load them. The aliases of these commands are denied too. |
| GitHub Enterprise, codespaces, `gh attestation verify` and everything else that needs another host | Not available. The proxy answers 404 for every other host. |

To watch the CI of a push, find its run with `gh run list --commit <full sha>`. Right after the push the list can be empty, so look again after a short wait. Then run `gh run watch <id> --exit-status`, which ends with the run and fails when the run failed. With the profile, sessions are told to do the same after a push.

## When it does not work

`gh` never goes around the proxy. When the proxy does not run, `gh` fails with a connection error that names `~/.local/state/claude-gh/sock`. A `gh` from a project's dev shell takes the place of this one inside that shell, and has no token.

The service does not start in three cases, and does not try again by itself:

- The token file does not exist.
- Your user cannot read the file. The journal then says `Failed to set up credentials: Permission denied`.
- The file does not hold exactly one fine-grained token.

`systemctl --user status claude-gh` and `journalctl --user -u claude-gh` on the host say which one it is. Correct the file and start the service with `systemctl --user start claude-gh`.

When the service is active but GitHub refuses a request, the answer usually tells what is wrong with the token:

- 401 `Bad credentials`: the token has expired or was revoked.
- 404, or `Could not resolve to a Repository`: the token does not select the repository.
- 403 `Resource not accessible by personal access token`: the token lacks a permission.

## Renew the token

The service reads the token only when it starts. After you have replaced the token in the file, restart it on the host:

```sh
systemctl --user restart claude-gh
```

Running sessions use the new token at once.
