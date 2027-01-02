# Jobs

A job is a command in a jail of its own that keeps running after its session has ended. There is no restart and no queue. A job does not survive a reboot, and survives your logout only with linger.

[Commands](commands.md#approvals-away-runs-and-jobs) lists the `jail-job` commands.

See [the security limits of jobs](security/jobs.md).

## Start

```sh
jail-job start --name <name> --reason '<what it does and what for>' '<command>'
```

A job starts in the current directory, after a host prompt or an [approval ahead](approvals.md), and `start` returns once it runs with its network.

A name is 1 to 32 of `a-z`, `0-9` and `-`, not starting with `-`. The command is one line of up to 1000 printable ASCII characters.

> [!WARNING]
> The prompt, the job's record and the journal show the command, so put no secret in it.

## What a job gets

| A job has | A job lacks |
| --- | --- |
| the repository, with a read-only `.git` (no commit, no fetch) | a terminal |
| the jail's `~/.cache` | `~/.claude` and `~/.claude.json` |
| `claude.jail.extraBindPaths`, except entries that overlap `~/.claude-mem` | the SSH agent |
| `/nix`, docker and the filtered network | `host-run` |
| `claude.jail.env` and `passEnv` | the gateway key |
| the GPU, when the session has it | programs found only through `~/.nix-profile` |

A job is refused when its repository is, contains or lies below `~/.config/git`, `~/.gitconfig` or `~/.claude-mem`. `~/.config`, for example, contains the first. Symlinks are followed, also one at `~/.config/git/config`, so a dotfiles repository that holds your git configuration is refused. The same holds for an extra path, except that an entry whose own path lies inside or contains `~/.claude-mem` is left out of the job and does not refuse it. What is refused [for a session](sessions.md#when-a-start-is-refused) is refused for a job too.

A job also lacks `~/.local/state/claude-paste`, so the path of a [pasted image](sessions.md#pasting-images) does not work in a `jail-job` command. Copy the image into the repository first.

An `LD_*` variable of `passEnv` is always empty in a job. Put such a value into the command itself, for example `LD_LIBRARY_PATH=… python train.py`.

## End

A job ends with its command, and processes the command leaves behind are then killed at once. It also ends on `stop`: every process gets SIGTERM, and SIGKILL after 120 s. The program needs its own SIGTERM handler to save its state.

A stopped job normally shows `exited 143`. A program started with `exec`, or a command with its own TERM trap, that ends with 0 after `stop` shows `unknown`, since systemd unloads the unit.

## List, logs and stop

`list`, `logs` and `stop` cover the jobs of this repository, meaning of the directory the session's jail is rooted in, so a worktree counts separately. `stop` needs no prompt.

`logs <name>` prints the last 40 lines, or with `-n N` the last `N`, at most 200 and 16 KiB. A name is free again once its job has ended, and then means the newest job of that name.

## Sessions and jobs

- Meta and child sessions cannot use `jail-job`, and `CLAUDE_HOST_EXEC=off` turns it off.
- A child session can start in a repository where a job runs; the launch prompt names the job. A child launch is refused when a job starts while its launch prompt is open, and can be requested again.
- When a session ends, it names the jobs of its repository that still run.
- See [Agent sweep](agent-sweep.md).

## Records and logs

Records and logs are in `~/.local/state/claude-job`. Finished ones are kept for at least 14 days after the end systemd reports, or without that after the time of the log file, which the job itself can change. A log is not rotated.

A repository that is, contains or lies below that directory is refused, also for sessions.

The journal has starts and stops under `claude-host-exec`, and network errors under `claude-jail-net`.
