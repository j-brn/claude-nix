# Sessions

A `claude` or `claude-meta` started in a terminal runs in a private tmux.

## Leaving and returning

F8, a closed window or a lost connection leaves the session running, with Claude and its host services, until Claude exits. This includes a `claude-meta` that is still at its first question. [`claude-attach`](commands.md#claude-attach) brings you back.

To survive an SSH logout, logind's `KillUserProcesses` must be off, as it is by default on NixOS. Linger alone is not enough.

## Keys

| Key | Action |
| --- | --- |
| F6 | Shows the [usage resets](usage-report.md) that help now, with `claude.gateway.watch.enable` set. |
| F7 | [Unlocks the SSH agent's keys](unlocking.md), with `claude.jail.sshAgentUnlock` set. |
| F8 | Leaves the session running and returns you to your shell. |
| F9 | Opens the host shell, then switches between it and Claude. |
| F10 | In `claude-meta`, shows or hides the task panel. |
| F11 | In `claude-meta`, returns from a child session. |
| F12 | In `claude-meta`, steps through the child sessions. |

## Host shell

F9 opens a host shell, which is not jailed, below Claude. F9 then switches between the two. `exit` closes the shell, and so does the end of Claude. In a child session's view, F9 opens that child's shell.

The shell starts in the launch directory with your shell configuration. Opening it can therefore already run code the jail left there, see [Sessions and the host shell](security/sessions.md#the-f9-shell). If that directory was moved or replaced by a symlink, the shell starts in your home directory and says so.

Under 100 columns, one of Claude and the shell fills the window. A click selects a pane.

## Host prompts

A host prompt shows in an attached terminal and moves to the one that attached last. With none attached it waits, within [`claude.jail.promptTimeout`](reference/home-manager.md#claudejailprompttimeout). A prompt taller than the terminal scrolls with the arrow and page keys, and you can approve it only once its last row is on screen. See [Host prompts](security/host-prompts.md#answering-a-prompt).

## Dialog mode

A `claude` or `claude-meta` gets no tmux of its own in these cases:

- `CLAUDE_PROMPT=dialog` is set, or `claude.jail.promptMode = "dialog"`.
- stdin, stdout or stderr is not a terminal.

It then ends with its terminal, is not listed, has no F6, F7, F8 or F9 and does not show the notice of the reset offer. Child sessions always run in the task's tmux.

## When a start is refused

A session or job is refused in these cases:

- Its jail would get a path that is, contains or lies below `$XDG_RUNTIME_DIR`, such as a launch directory there.
- The root of the session, its repository or else the launch directory, is or contains your home directory or [`claude.projectsDir`](reference/home-manager.md#claudeprojectsdir).
- That root is, contains or lies below the records of tasks, `~/.local/state/claude-task`. Only the meta orchestrator starts there, in the directory of its task.
- That root is, contains or lies below the [records of jobs](jobs.md#records-and-logs), `~/.local/state/claude-job`.
- Its jail could read the [phrase file](unlocking.md#typing-the-password-on-the-approval-screen) of `claude.jail.unlockPhraseFile`.
- `~/.config/git` lies in the session root and is or passes through a symlink, as for a session started in `~/.config`.
