---
name: disk-and-worktrees
description: Manages free disk space and git worktrees on a shared machine. Use before a large build or download, when free disk space is low, and when creating or removing a git worktree.
---

Check free space on the relevant filesystems before substantial builds or downloads and after major phases. Remove exact task-owned disposable paths after their final consumer, including failed-attempt artifacts, and keep reusable build caches while the task still needs them. The docker daemon is shared with other sessions, so give what the task creates a name unique to the task, such as a compose project name set with `-p` or an image tag, and remove only that, by name or ID. Never remove an image the task only pulled, and never use `docker ... prune`.

Create a worktree under the repository's `.claude/worktrees/`, never inside `target/` or other build output. When done with it, integrate its branch by rebase and fast-forward, or commit, then remove it with plain `git worktree remove` after confirming nobody still uses it. A worktree named `task-…`, or whose branch has the name of a task, belongs to a child session of that task; leave it alone unless this session is that child session, which follows its own rules. In a jail that started after the worktree was made, `git worktree remove` fails half-way; when `/proc/self/mountinfo` lists a path below the worktree's `.git/worktrees/<name>/`, leave the removal to the sweep. `git worktree lock` keeps a worktree out of the sweep's reach.

`agent-sweep` runs hourly: it strips build output from linked worktrees idle for 24 hours and removes the ones that are clean and merged. Rely on it instead of guessing from age whether another session's worktree is abandoned.

This machine has no automatic Nix garbage collection, and none happens here. Never run `nix-collect-garbage`, prune generations, delete store paths or remove shared caches. If space is still short after cleaning owned artifacts, report the consumers, and carry remaining owned paths into a handoff.
