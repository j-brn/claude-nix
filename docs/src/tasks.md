# Cross-repository tasks

`claude-meta [<task> [<repo>...]]` starts a task that spans several repositories. It needs `claude.task.enable`, which the profile sets.

The session it starts is the meta orchestrator. It starts child sessions in the repositories, after you approve the launch in a host prompt or [ahead](approvals.md). With the profile, it plans the task with you, relays the children's open decisions to you and writes the final report.

[Commands](commands.md#sessions-and-tasks) lists its options.

The [keys for the task panel and child sessions](sessions.md#keys) are F10 to F12.

## Child sessions

Child sessions follow most [launch variables](launch-variables.md#child-sessions) of the `claude-meta` launch.

The launcher sets `CLAUDE_BIND_RO` for a child session. A child is refused unless it lists exactly one task directory.

For permission dialogs and restarts in a child session, see [Away runs](away.md#while-you-are-away).

See [the security limits of cross-repository tasks](security/tasks.md).

With the profile, a plan may propose the [preset `hetzner`](gateway.md#hetzner-preset) for a child session. It does so only for a line session, a child session that works one line of a repository's packages, because the repository's main session under `anthropic` reviews its commits before it integrates them.

After a model refused a step, you can also relaunch a repository's main session under `hetzner`. The question says before you choose that no session under `anthropic` then reviews its commits.

## The `view` state and nudges

A nudge is the `continue` that the meta session types into an idle child session.

A child shows `view` in the meta task's strip, panel and `task-status` while it displays an agent's transcript or Claude Code's agents screen (Left on an empty prompt) instead of its own session. The meta session does not type into it then, so a nudge is refused. Another state, such as `prompt` or `waiting`, may show instead of `view`.

Nudges need [the profile](profile.md) (`homeModules.profile`), whose mod reports the view. Without it every nudge is refused.

Once the agents screen was opened in a child, it is not nudged until its session restarts, and an agent's transcript opened there no longer shows `view`.

A child session can influence this state, see [the security limits](security/tasks.md#the-view-file).

## Worktrees

Child sessions of several tasks can work in one repository at once, each in a git worktree of its task, `.claude/worktrees/<task>`. The launch prompt names the other tasks that run there.

- Uncommitted changes in the main checkout do not stop a child launch.
- A normal session open in the repository does refuse a child launch.
- After a push, the child fast-forwards the main checkout when it can.
- The task's report lists the worktrees and branches named after the task that stay behind.
- See [Agent sweep](agent-sweep.md) for what is removed later.

[Jobs](jobs.md#sessions-and-jobs) also affect child launches.
