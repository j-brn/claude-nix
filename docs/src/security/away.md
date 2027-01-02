# Security of approvals ahead and away runs

[Approvals ahead](../approvals.md) describes what you can approve and the two modes. [Away runs](../away.md) describes `/away` and `/back`.

## What to do

- On the server, protect every branch that you approve for pushes, see [Push approvals](#push-approvals).
- Read every entry in the host prompt. The host checks the form of a request, not whether it is safe. Only you judge that, in the prompt. A request without entries needs no prompt and approves nothing, but in `away` mode it starts the refusals.

## What a session can do with an approval

For up to 24 h, whether you are at the machine or away, a session that follows injected instructions, or any other program in its jail such as a build script, can use what you approved:

- push anything to a listed branch, rewrites included, up to the number, which may start CI or a deploy
- create a listed branch with any content, which may start CI
- run a listed command after changing the files it reads, and so run any code outside the jail with your rights, as root where `sudo` asks for no password
- start a listed job, which runs in a jail, after changing the files it reads
- start a listed child session with any brief
- merge a listed pull request at the head and base that the prompt showed, which may start CI or a deploy; the base is compared by its name, so its commits can change until the merge
- run a listed workflow with what its branch or tag holds then, with the repository's secrets

The session chooses the mode of a request, and it can ask again as often as you say yes. Each yes starts the numbers and the deadline anew. The rule that a force push uses no approval binds only a session that follows its rules.

The plans and handoffs of a plain session lie below `~/.claude`, which your other jails can write, so they are no evidence of an approval. Only an instruction makes the session look at [its own file](../approvals.md#how-long-an-approval-lasts) instead. Any program in the session's own jail, such as a build script, can write that file too, so it only keeps other jails out. A forged entry can make the session leave out its question in the chat, but the host checks each entry itself, so nothing that you did not approve on the host runs without a prompt because of such a file.

## Push approvals

Any process in a jail that a push approval covers can rewrite the approved branch, because the host cannot tell a force push from a fast-forward. The journal under `claude-ssh-agent` records the old and new commit of each approved push. The line is written before the server answers, so it does not prove that the push arrived.

In a task, a push approval is for the whole task, not for one child session: every child can use it. In a plain session it covers only that jail. Only instructions decide which commits go out.

Whether a push creates a branch is taken from the client. The git server stops a false claim.

## Commands and jobs approved ahead

A command approved ahead is matched by its exact text and directory, not by what it reads. A job is matched by its name, command and directory, and by whether the repository has a `.git` as the prompt showed it. Scripts, configuration and other files they read can change after you approve.

A switch or deploy approved ahead activates as root what its branch holds when it runs, including what the sessions pushed after you approved, and you have not read it. The switch command that the `pre-approve` skill writes limits how many commits and which files may differ, not what they hold or what a changed `flake.lock` points to, and only instructions make the session use that command.

The command prompt adds `Builds and activates as root whatever that branch holds then, …` only when a command contains `nixos-rebuild` or `--sudo`. Quoting inside the command can avoid that, and other deploy tools do not add it, so a missing line proves nothing.

A job start that was matched just before a revoke still runs.

## Launches approved ahead

The prompt does not show the briefs. A child session follows whatever brief the session gives it, also one written after you approve.

A listed launch in a repository that is new to the task adds it without another prompt: it gets folder trust, and every later child can read it, untracked files included.

A launch that was matched just before a revoke still starts.

Two launchers that start at the same instant do not see each other, so an approved launch can start beside another task's session.

## What is refused beside an approval

[Away runs](../away.md#while-you-are-away) lists what each `away` approval refuses, and [Modes](../approvals.md#modes) says what an `attended` one does.

The `away` refusals start only once the approval is stored. A login, `host-run` or `jail-job start` in the instant after your yes can still open an ordinary prompt. A login prompt that was already open stays until it is answered or times out, and a yes to it still counts. An SSH connection approved earlier stays usable. Git signatures in `confirm` mode prompt as before.

No approval limits reads through the git relay, `gh`, the [GitHub tools](github-mcp.md) or the internet. A session can still read and send out what they reach.

## Revoke and deadline

`/back` asks for the revoke from inside the jail, so a session can leave it out, delay it or send it early. After an early revoke, other requests prompt again. The host enforces only the deadline, after which it approves no further push, command, job, launch, merge or workflow run. The refusals of an `away` approval last past the deadline, until the revoke or a normal end of the session.

A revoke and the deadline cut off a running push. Neither stops a command, job or child session that has started. A job also outlives the session.

A server may still apply a push whose pack was sent in full before the revoke or the deadline.

A revoke closes an open approval prompt for pushes or launches in tmux, but not one for commands and jobs or for merges and workflow runs, and no dialog. A late yes counts for nothing. A revoke in the instant before a merge or workflow run is sent is confirmed, and the request still goes out. Until a launch dialog is answered or times out, the launcher answers `busy`.

When the SSH agent filter of the session that asked for a push approval is killed, for example by the OOM killer, the approval stays on the host. Child sessions of the task that still run can push to the listed branches until the deadline. Under an `away` approval their other logins stay refused until the next start of the meta session.

## Unlock dialogs

An unlock dialog of `claude.jail.sshAgentUnlock` that was already open when you gave an `away` push approval, from a program run without the unlock screen, can stay up until its timeout.
