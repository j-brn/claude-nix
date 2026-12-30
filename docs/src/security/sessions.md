# Sessions and the host shell

[Sessions](../sessions.md) describes the terminal, the keys and the host shell.

## What to do

- Trust a shell only after you pressed F9 and see both labels.
- Run nothing in the F9 shell that must not be interrupted.

## Session lifetime

A session outlives its terminals and keeps its SSH agent filter, host command broker and network until Claude exits.

## The F9 shell

The F9 shell has your rights and starts in a directory the jail can write, or in your home directory when that one was moved or replaced by a symlink. Your shell configuration runs there before you type anything:

- A prompt such as starship runs `git status`, which runs a filter command from a `.git` that the jail made in the subdirectory the session was launched in.
- direnv, once you allowed the `.envrc`, loads files under `.direnv` that the jail can write.

That code has your rights, and so root where `sudo` asks for no password.

The shell and what runs in it end when Claude exits, which the jail can cause at any time.

Text you copy from Claude's pane into the shell runs with your rights.

## Telling the panes apart

While no shell is open, Claude's pane has no label, so Claude can draw a shell and its label too.

## Function keys on slow links

The jail's tmux has `escape-time 0`, so on a slow link a function key that arrives in parts can be typed as text into the active pane, also the host shell. An outer tmux of yours with `escape-time 0` can cause the same.
