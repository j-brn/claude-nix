# Security of jobs

[Jobs](../jobs.md) describes `jail-job`.

## What a job keeps

A `jail-job` job keeps the repository, the jail's cache, the extra paths, the network, docker and the GPU until it ends, also after its session has ended.

A job reaches the forwarded MCP ports, so it can read all the [GitLab token](gitlab.md) covers. It can also read and write the [synced memories](memory-sync.md).

Containers a job starts survive `jail-job stop`.

A job started below `~/.config`, outside `~/.config/git`, can write the configuration of other host programs there, such as systemd user units.

The [launch checks](sessions.md#what-the-launch-checks-miss) of a job have the same limits as those of a session.

A job can make a `.git` in a repository root that has none, also after its session has ended, as a session can.

Stopping `claude-egress` removes the egress filter from running jobs too.

## Approval, logs and records

The approval covers the command string, not the files it runs, which can change before and after you approve it.

Every session rooted in the same directory as the job (a worktree counts separately) that has `jail-job` can read its log and stop it without a prompt. The log is untrusted.

When systemd does not report a job's end, the 14 days it is kept count from the time of its log file, which the job can change.
