# Commands

## Sessions and tasks

| Command | What it does |
| --- | --- |
| `claude` | Starts Claude Code in the jail. See [Sessions](sessions.md). |
| `claude-meta [<task> [<repo>...]]` | Starts a task across several repositories. `--from <handoff>` plans from a handoff, `--list` lists tasks and `--clear` deletes finished ones. Needs `claude.task.enable`, which the profile sets. See [Cross-repository tasks](tasks.md). |
| `claude-attach [<word>]`, `claude-attach <task> <session>` | Lists the running sessions and jobs, also over SSH, and attaches to the number you enter. See [below](#claude-attach). |

### claude-attach

The list also holds the jobs of all repositories. A job's number follows its log, and Ctrl-C returns to the list while the job goes on.

`<word>` narrows the list. It is the start of a repository, task or job name, or a task id or socket pid. A single running session or job opens at once.

`prompt` marks a session where a host prompt waits. `working` and `idle` are guesses.

## Gateway

| Command | What it does |
| --- | --- |
| `claude-gateway login [claude\|codex\|antigravity\|kimi\|kimi-ai\|xai]` | Signs the model [gateway](gateway.md) in to a provider, `claude` by default. It writes the account file anew, so keys you set there by hand, such as `disabled`, are gone after a renewal. |
| `claude-gateway key` | Creates the gateway's client key without a login. See [Gateway](gateway.md). |
| `claude-gateway usage` | Prints account limits and the usage resets of Claude accounts. See [Gateway](gateway.md). |
| `claude-gateway reset <account> [<grant>]` | Uses up one usage reset for good, after you confirm it in a terminal. See [Gateway](gateway.md). |
| `claude-gateway offer` | In a host terminal, shows the usage resets that help now and uses the one you pick. See [Usage report](usage-report.md). |
| `claude-gateway watch` | Reads the account limits once and writes the report. See [Usage report](usage-report.md). |
| `claude-gateway stats [today\|7d\|30d\|all] [--by account\|model\|project]` | Prints the token statistics, of 7 days by default. See [Usage report](usage-report.md). |

## Disk space

| Command | What it does |
| --- | --- |
| `agent-sweep [--dry-run] <dir>` | Reclaims disk space from idle worktrees and unused cargo output under `<dir>`. A timer also runs it hourly on `claude.projectsDir`. It leaves the repository of a running job or an open session alone. See [Agent sweep](agent-sweep.md). |

## Host access

These commands run inside the jail.

| Command | What it does |
| --- | --- |
| `host-run --reason '<what it does and what for>' '<command>'` | Runs a command on the host after you approve it. The reason is 10 to 120 printable ASCII characters. |
| `host-run --grant '<json>'` | Asks you, in one host prompt, to approve host commands ahead, or revokes that. See [Away runs](away.md#approvals-ahead). |
| `"$GIT_SSH_COMMAND" --push-grant request\|revoke …` | Asks you, in one host prompt, to approve pushes ahead, or revokes that. See [Away runs](away.md#approvals-ahead). |
| `ssh`, `scp`, `sftp`, `rsync` | Log in as any user to a host in `claude.jail.knownHosts`. You approve each login, and a hook asks the session for a reason in `CLAUDE_SSH_REASON`. |

## Away runs and jobs

| Command | What it does |
| --- | --- |
| `/away [<duration>\|until <time>] [<extra work>]` | Prepares a run without you. A skill of the profile. See [Away runs](away.md). |
| `/back` | Ends that run and reports. See [Away runs](away.md). |
| `jail-job start --name <name> --reason '<what it does and what for>' '<command>'` | Inside the jail, runs work that outlives the session, such as a model training, after you approve it on the host. See [Jobs](jobs.md). |
| `jail-job list`, `jail-job logs <name> [-n N]`, `jail-job stop <name>` | Inside the jail, list, read and stop jobs. See [Jobs](jobs.md). |

## Tools in the jail

| Command | What it does |
| --- | --- |
| `python3` | Inside the jail and in a job, a Python without packages. It is last on `PATH`, so a `python3` from your profile or a dev shell wins. |
| `graphify` | Queries a graph of the repository, which [the profile](profile.md) builds in `graphify-out/` in the background at session start. Git ignores that directory only where `programs.git.enable` is on. |
