# Commands

## Sessions and tasks

| Command | What it does |
| --- | --- |
| `claude` | Starts Claude Code in the jail. See [Sessions](sessions.md). |
| `claude-meta` | Starts a task across several repositories, as `claude-meta [<task> [<repo>...]]`. `--from <handoff>` plans from a handoff, `--list` lists tasks and `--clear` deletes finished ones. Needs `claude.task.enable`, which the profile sets. See [Cross-repository tasks](tasks.md). |
| `claude-attach` | Lists the running sessions and jobs, also over SSH, and attaches to the number you enter. Takes `[<word>]` or `<task> <session>`. See [below](#claude-attach). |
| `claude-paste-image send <host>` | Run on the machine you sit at, for a session you reach over SSH. It stores the image of your clipboard on `<host>` and puts its path into your local clipboard. See [below](#claude-paste-image). |

### claude-attach

The list also holds the jobs of all repositories. A job's number follows its log, and Ctrl-C returns to the list while the job goes on.

`<word>` narrows the list. It is the start of a repository, task or job name, or a task id or socket pid. A single running session or job opens at once.

`prompt` marks a session where a host prompt waits. `working` and `idle` are guesses.

### claude-paste-image

Run `claude-paste-image send <host>` by hand or from a hotkey on the machine you sit at, then paste the path as text into the session. [Pasting images](sessions.md#pasting-images) describes the stored images.

It needs all of these:

- claude-nix on both machines
- a `claude` started once on `<host>`
- an SSH login to `<host>` that asks for nothing (`BatchMode`)
- Wayland on the machine you sit at, since it reads the clipboard with `wl-paste`

`<host>` is a host name or an alias of `~/.ssh/config`. It cannot be `user@host`, a host with a port or an IPv6 address; put those into the SSH configuration. `send` [trusts that host with the image](security/sessions.md#pasting-images).

## Gateway

| Command | What it does |
| --- | --- |
| `claude-gateway login` | Signs the model gateway in to a provider. See [Gateway](gateway.md). |
| `claude-gateway key` | Creates the gateway's client key without a login. See [Gateway](gateway.md). |
| `claude-gateway usage` | Prints account limits and the usage resets of Claude accounts. See [Gateway](gateway.md). |
| `claude-gateway reset` | Takes `<account> [<grant>]`. Uses up one usage reset for good, after you confirm it in a terminal. See [Gateway](gateway.md). |
| `claude-gateway offer` | In a host terminal, shows the usage resets that help now and uses the one you pick. See [Usage report](usage-report.md). |
| `claude-gateway watch` | Reads the account limits once and writes the report. See [Usage report](usage-report.md). |
| `claude-gateway stats` | Prints the token statistics. Takes a range, `today`, `7d` (the default), `30d` or `all`, and `--by account`, `--by model` or `--by project`. See [Usage report](usage-report.md). |

## Disk space

| Command | What it does |
| --- | --- |
| `agent-sweep` | Reclaims disk space from idle worktrees and unused cargo output under a directory: `agent-sweep [--dry-run] <dir>`. A timer also runs it hourly on `claude.projectsDir`. It leaves the repository of a running job or an open session alone. See [Agent sweep](agent-sweep.md). |

## Host access

These commands run inside the jail.

| Command | What it does |
| --- | --- |
| `host-run` | Runs a command on the host after you approve it: `host-run --reason '<what it does and what for>' '<command>'`. The reason is 10 to 120 printable ASCII characters. |
| `host-run --grant` | Takes `'<json>'`. Asks you, in one host prompt, to approve host commands and job starts ahead, or revokes that. See [Approvals ahead](approvals.md#host-commands-and-jobs). |
| `--push-grant` | Runs as `"$GIT_SSH_COMMAND" --push-grant …`. With `attended\|away …`, asks you in one host prompt to approve pushes ahead; with `revoke`, revokes that. See [Approvals ahead](approvals.md#pushes). |
| `task-launch` | In a meta session, with `{"grant":…}`, asks you in one host prompt to approve child launches ahead; with `{"revoke":{}}`, revokes that. See [Approvals ahead](approvals.md#launches). |
| `ssh`, `scp`, `sftp`, `rsync` | Log in as any user to a known host. You approve each login, and a hook asks the session for a reason in `CLAUDE_SSH_REASON`. |

## Approvals, away runs and jobs

| Command | What it does |
| --- | --- |
| `/pre-approve` | Has pushes, host commands, job starts, child launches, merges and workflow runs approved ahead: `/pre-approve [<duration>] [<what to approve>]`. A skill of the profile. See [Approvals ahead](approvals.md). |
| `/away` | Prepares a run without you: `/away [<duration>\|until <time>] [<extra work>]`. A skill of the profile. See [Away runs](away.md). |
| `/back` | Ends that run and reports. See [Away runs](away.md). |
| `jail-job start` | Inside the jail, runs work that outlives the session, such as a model training, after you approve it on the host. See [Jobs](jobs.md#start) for its arguments. |
| `jail-job list`, `logs`, `stop` | Inside the jail, list, read and stop jobs: `jail-job list`, `jail-job logs <name> [-n N]`, `jail-job stop <name>`. See [Jobs](jobs.md). |

## Tools in the jail

| Command | What it does |
| --- | --- |
| `python3` | Inside the jail and in a job, a Python without packages. It is last on `PATH`, so a `python3` from your profile or a dev shell wins. |
| `gh` | Inside the jail, with `claude.gh.enable`, the GitHub CLI. Jobs do not get it. See [GitHub CLI](github.md). |
| `claude-github` | Inside the jail, with `claude.githubMcp.enable`, the client of the [GitHub tools](github-mcp.md). With `grant` or `revoke`, it has merges and workflow runs [approved ahead](approvals.md#merges-and-workflow-runs), or ends that. |
| `graphify` | Queries a graph of the repository, which [the profile](profile.md) builds in `graphify-out/` in the background at session start. Git ignores that directory only where `programs.git.enable` is on. |
