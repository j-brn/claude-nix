# Host prompts

## What to do

- Deny a prompt when you are unsure what its command does. Terminals that reorder right-to-left text can show a command differently from what runs.
- Look at the screen before you press Enter. A prompt also takes over the terminal while you type in the F9 shell.

## Approved host commands

An approved `host-run` command runs with your full rights and can tamper with later prompts.

The host command broker drops variables such as `KUBECONFIG` that name jail-writable paths, which in a discovery task include the whole projects directory. An approved command can then hit its default target.

An approved `host-run` command gets no `LD_*` variable of the launching shell. A command that needs one has to set it itself, as in `LD_LIBRARY_PATH=… command`, which the prompt then shows.

`host-run`, `jail-job start` and a request to approve commands or jobs ahead refuse a directory that is not named by its real path. The refusal reads the same as for a directory that is missing or not shared, so it does not tell a session which host paths exist. `host-run` and `jail-job` send the real path themselves, so a shell that went through a symlink works.

What such a command can do to unlocking is on [Unlocking](unlocking.md#approved-host-commands).

## What a prompt shows

The reason an SSH, `host-run` or `jail-job` prompt shows is written by the session and is not checked.

Rows of a `host-run`, `jail-job` or [GitHub](github-mcp.md) prompt that start with `»` are quoted text, such as the command, directory and reason.

The session's screen that a prompt can show is the one from when the prompt appeared.

## Answering a prompt

A terminal prompt that fits starts with Allow selected, so Enter approves it once no key has arrived for a second.

In a taller prompt, Allow can be chosen only once the last row is on screen, and is then already selected, so an Enter meant to go on approves after a quiet second. Reaching the last row means the text was sent to the terminal, not that it was shown or read: with fast paging on a slow link, tmux can drop the pages in between.

A zenity dialog stays on screen after its request was cancelled, until you answer it or it times out. An approval ahead answered then approves nothing, but `30 min` on a signature dialog still allows that key.

A terminal that attaches to a `claude-meta` session, sends Enter and disconnects within some tens of milliseconds can still answer a prompt open in a child's view (F12).
