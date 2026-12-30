# Security of away runs

[Away runs](../away.md) describes `/away`, `/back` and what an approval covers.

## What to do

On the server, protect every branch that you approve for pushes, because the host cannot tell a force push from a fast-forward.

## Push approvals

Any process in a jail that a push approval covers can rewrite the approved branch, because the host cannot tell a force push from a fast-forward. The journal under `claude-ssh-agent` records the old and new commit of each approved push.

A push approval is for the whole task, not for one child session: every child of the task can use it. Only instructions decide which commits go out.

## Commands approved ahead

A command approved ahead is matched by its exact text and directory, not by what it reads. Scripts, configuration and other files it reads can change after you approve.

A switch or deploy approved ahead activates as root what its branch holds when it runs, including what the sessions pushed after you approved, and you have not read it. The switch command that `/away` writes limits how many commits and which files may differ, not what they hold or what a changed `flake.lock` points to, and only instructions make the session use that command.

The command prompt adds `Builds and activates as root whatever that branch holds then, …` only when a command contains `nixos-rebuild` or `--sudo`. Quoting inside the command can avoid that, and other deploy tools do not add it, so a missing line proves nothing.

## What is refused beside an approval

Under an approval, the refusal of everything it does not list starts only once it is stored. A login, `host-run` or `jail-job start` in the instant after your yes can still open an ordinary prompt. Git signatures in `confirm` mode prompt as before.

## Revoke and deadline

`/back` asks for the revoke from inside the jail, so a session can leave it out or delay it. The host enforces only the deadline, after which it approves no further push or command and cuts off a running push. The refusal of other logins, `host-run` commands and jobs lasts past the deadline, until the revoke or a normal end of the session.

A revoke cuts off a running push too. Neither a revoke nor the deadline stops a command that has started.

A server may still apply a push whose pack was sent in full before the revoke or the deadline.

When the SSH agent filter of the session that asked for a push approval is killed, for example by the OOM killer, the approval stays on the host. Child sessions of the task that still run can push to the listed branches until the deadline, and their other logins stay refused until the next start of the meta session.

## Unlock dialogs

An unlock dialog of `claude.jail.sshAgentUnlock` that was already open when you gave the push approval, from a program run without the unlock screen, can stay up until its timeout.
