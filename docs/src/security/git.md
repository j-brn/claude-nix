# Git

## Host git can run what the jail wrote

Host `git status`, `diff` or `commit` in a repository the jail wrote to can still run jail code, through nested repositories or submodules.

## What the read-only guards do not cover

A read-only mount in a running jail is lost when a host program replaces the mounted file, as host `git config`, `git remote add` and `git push -u` do with `.git/config`. That jail can then write the file until it is restarted.

These are not guarded:

- `.git/modules`
- worktrees, nested repositories and submodules created during a session
- a `core.hooksPath` or `include.path` that points into a jail-writable path
- repositories below a launch directory that is not itself a repository

A session can plant a guarded file that makes later launches in that repository fail until you remove it.

## Your host git configuration

When `~/.config/git` is a symlink to a directory a jail can write, such as one in a dotfiles repository you start a session in or in `claude.jail.extraBindPaths`, that session can change the configuration host git uses, although the jail's mount at `~/.config/git` is read-only. A session that can write `~/.config` or that repository can also point `~/.config/git` elsewhere, and the next jail then gets that target read-only. A launch is refused for such a symlink only when `~/.config/git` itself lies in the session root or the root lies below the target. A symlink at `~/.config/git/config` or `~/.gitconfig` carries the same risk: a session that can write its target can change the configuration, and no launch check refuses that.

A session started in `~/.config` can write the other host configuration there, including files that make host programs run commands, such as systemd user units and the configuration of your shell, window manager or direnv. When `~/.config/git` does not exist, it can create it and so choose the configuration that host git uses. No launch check refuses that.

A session cannot start below `~/.config/git`, such as in `~/.config/git/hooks`. A job has no read-only mount of `~/.config/git`, so [more is refused for it](../jobs.md#what-a-job-gets).

The launch checks do not look at what your git configuration names with `include.path` or `core.hooksPath`, nor at other symlinks inside `~/.config/git`, such as one at `hooks`.

## Commits and child sessions

A signed local commit is not necessarily reviewed: sessions review a range before a push, an integration or a hand-over, and a run that ends early leaves unreviewed commits on the branch.

A `.git` that a child session's output directory holds at launch is guarded, but its content is the child's.

## The git directory

Sessions can write most of the git directory and so influence calls on the host in ways other than through [`crane-cargo` records](host-tools.md#crane-cargo-records), which are kept in the cache directory.

## `safe.bareRepository`

`safe.bareRepository` covers only git that reads `/etc/gitconfig`. A user setting overrides it, and libgit2 and gitoxide are untested.
