# Agent sweep

`agent-sweep [--dry-run] <dir>` reclaims disk space from idle worktrees and unused cargo output under `<dir>`. A timer also runs it hourly on [`claude.projectsDir`](reference/home-manager.md#claudeprojectsdir). `--dry-run` reports what it would remove.

## What it removes

In a linked worktree that has not changed for [`claude.agentSweep.idleHours`](reference/home-manager.md#claudeagentsweepidlehours), 24 by default:

- cargo build output, `.direnv` and `node_modules`, where git tracks no file in them
- the worktree itself, when it has no other changed, untracked or ignored files, holds no other repository and its `HEAD` is merged into the default branch

The default branch is the first of [`claude.agentSweep.defaultBranches`](reference/home-manager.md#claudeagentsweepdefaultbranches) that the repository has: `origin/HEAD`, then `main`, then `master` by default. The others are not tested.

It removes no branches, and it leaves locked worktrees alone.

In a main checkout it removes only cargo build output that is older than [`claude.agentSweep.cargoSweepDays`](reference/home-manager.md#claudeagentsweepcargosweepdays), 7 by default. It keeps output that a newer build depends on. For cargo before 1.100 it leaves the choice to `cargo sweep --time`, apart from incremental data. It skips a target directory in which cargo is building.

## Running jobs and open sessions

`agent-sweep` removes no build output and no worktree in the repository of a job or session that was running when the sweep began, including worktrees nested in it. A session that stays open in a main checkout therefore keeps the worktrees nested in it from being swept.

These are not covered by that rule:

- A linked worktree outside the repository's directory is swept as usual.
- Repositories that a session can only read are swept as usual.
- If you rename the repository's directory while the job or session runs, `agent-sweep` no longer recognises it.

## When it sweeps nothing

`agent-sweep` sweeps nothing at all, and says so, in these cases:

- It cannot read the record of a running job or session.
- A unit that is neither a job nor a session runs in `claude.slice`.
- `XDG_RUNTIME_DIR` is not set.
- The user manager's cgroup is missing.

For the timer, that message is in the journal. A session started by a version without session records has none, so it stops every sweep until it ends.

## Processes outside jobs and sessions

The hourly run does not see processes outside jobs and sessions, such as an editor or a shell in a worktree. For those, only the idle rule and cargo's locks protect build output. A manual run sees them.
