# Security of cross-repository tasks

[Cross-repository tasks](../tasks.md) describes `claude-meta`, child sessions and their worktrees.

## What a task can read

A discovery task's meta orchestrator can read the whole projects directory, untracked files included, and has internet access.

A confirmed member repository gets folder trust, and all later child sessions of the task can read it.

## Approvals and prompts

Child sessions of a task make git signatures without a prompt, even when `claude.jail.sshAgentMode` says `confirm`. Only `off` holds for them.

A launch records only the path of the brief, so the brief can still change after you approve it. For a launch approved ahead, see [its limits](away.md#launches-approved-ahead).

The rules for child sessions on pushes and on work on a remote host are instructions, not hooks. Only the SSH login prompt enforces anything, or for an approved push the git relay, which checks its host, path, branch and count. An `away` push approval also refuses other logins. The question about a push shows the remote's name, not its URL.

## The `view` file

A child session writes the `view` file that says whether an agent's transcript is open (see [the `view` state](../tasks.md#the-view-state-and-nudges)), and controls the screen on which the launcher looks for the agents screen. It can so get a nudge refused, or `continue` typed into another view of itself.

## Sessions that share a repository

Child sessions of one repository, also of different tasks, can all write the whole repository and its `.git`, so each can change the branches, worktrees and files of the others. Only instructions and one [guard hook](guard-hooks.md) keep them apart.

A child of one task can plant code in the worktree of another task. The other child may then run it, commit it and sign it, and so expose the repositories that only the other task can read.

A jail gets the guards on a worktree's `commondir` and `config.worktree` when it starts. A jail already running when the worktree is made never gets them and can write both files until it ends.

The launch prompt names the other tasks that run in the repository when it opens, not one that starts while it is open.

Sessions of one repository share Claude Code's per-directory state and memory.

## Branches, pushes and your checkout

Any child of the repository can move a task branch. Only the rules tell the child to push exactly the SHA that was allowed; nothing enforces it.

A rebase before a push rewrites reviewed commits, and only instructions make sure the result is reviewed.

The fast-forward after a push changes files in your checkout.

## What the meta orchestrator runs and shows

A `.git` or bare repository the meta orchestrator creates in the task directory can run code in an approved host command there.

The meta orchestrator runs a deploy, a switch of this machine or a procedure on a remote host when you give it that run. Its rules for this are instructions, not hooks. The host prompt shows the command, not what it does to the target, and the effects you approve in the session reach you as the session reports them.

A deploy tool that an approved host command runs executes the pushed repository's code with your rights. It runs from a fresh clone outside every jail, so ignored files a child session left in a working tree do not reach it, but whatever was pushed does.

Task status, the panel, `--list` and `claude-attach` show what jails wrote, so they can be wrong. `--clear` trusts it to decide which tasks are finished.
