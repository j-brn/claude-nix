# Sessions and the host shell

[Sessions](../sessions.md) describes the terminal, the keys, the host shell, [copying code and links](../sessions.md#copying-code-and-links) and [pasting images](../sessions.md#pasting-images).

## What to do

- Trust a shell only after you pressed F9 and see both labels.
- Run nothing in the F9 shell that must not be interrupted.
- Read the preview of F5 before you press Enter, and [the text before you paste it](#copying-with-f5).
- Use `claude-paste-image send <host>` only with a host you trust with the image.

## Session lifetime

A session outlives its terminals and keeps its SSH agent filter, host command broker and network until Claude exits.

## What the launch checks miss

The launcher [refuses](../sessions.md#when-a-start-is-refused) a root or an extra path that overlaps the state of Claude or of the host services. `~/.claude-mem` is an exception for sessions, which may have it. The launcher does not notice:

- a state directory that is bind-mounted at a second path
- a symlink that is changed after the check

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

## Copying with F5

The popup runs on the host, but its list comes from two files that every jail can write: the hint in `~/.claude/copy`, which names the transcript, and the transcript itself. A hostile jail can therefore change what the list of another session offers. The preview is the only defence.

- A text of several lines gets a warning that a shell without bracketed paste runs them on paste.
- tmux does not report whether the terminal took the text, so the clipboard can still hold what it held before.

In Claude's pane, the label of a link can hide its target, also a `file:` target. Look at the target before you open it.

## Pasting images

- Every session's jail can read an image that Ctrl+V or `claude-paste-image` stored, until the first new image or session launch after 24 hours deletes it. That includes an image, or part of one, that was read but not pasted because the 0.7 s ran out.
- Whatever makes the terminal send Ctrl+V to Claude's pane triggers the read of the clipboard's image.
- When a local and an SSH terminal are attached to the same meta session, Ctrl+V over SSH can read the clipboard of the local machine. The reason is that a child's view keeps the environment of the terminal that attached last, also after that terminal left and when the view is opened again, until another terminal attaches.
- tmux holds the keys typed after Ctrl+V for up to about 0.7 s and then gives them to whatever the terminal shows. The limit is below the quiet second of a host prompt, so a held Enter does not approve one.
