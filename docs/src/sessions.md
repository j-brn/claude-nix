# Sessions

A `claude` or `claude-meta` started in a terminal runs in a private tmux.

## Leaving and returning

F8, a closed window or a lost connection leaves the session running, with Claude and its host services, until Claude exits. This includes a `claude-meta` that is still at its first question. [`claude-attach`](commands.md#claude-attach) brings you back.

To survive an SSH logout, logind's `KillUserProcesses` must be off, as it is by default on NixOS. Linger alone is not enough.

## Keys

| Key | Action |
| --- | --- |
| F5 | [Copies a code block or a link](#copying-code-and-links) of the last answers. |
| F6 | Shows the [usage resets](usage-report.md) that help now. |
| F7 | [Unlocks the SSH agent's keys](unlocking.md). |
| F8 | Leaves the session running and returns you to your shell. |
| F9 | Opens the host shell, then switches between it and Claude. |
| F10 | In `claude-meta`, shows or hides the task panel. |
| F11 | In `claude-meta`, returns from a child session. |
| F12 | In `claude-meta`, steps through the child sessions. |
| Ctrl+V | In Claude's pane, attaches the image in this machine's clipboard. See [Pasting images](#pasting-images). |

F5 needs the [profile](profile.md), F6 needs `claude.gateway.watch.enable`, and F7 needs `claude.jail.sshAgentUnlock`.

## Host shell

F9 opens a host shell, which is not jailed, below Claude. F9 then switches between the two. `exit` closes the shell, and so does the end of Claude. In a child session's view, F9 opens that child's shell.

The shell starts in the launch directory with your shell configuration. Opening it can therefore already run code the jail left there, see [Sessions and the host shell](security/sessions.md#the-f9-shell). If that directory was moved or replaced by a symlink, the shell starts in your home directory and says so.

Under 100 columns, one of Claude and the shell fills the window. A click selects a pane.

## Copying code and links

A mouse drag copies the screen, with Claude Code's indent and line breaks. F5 instead opens a popup on the host that lists the code blocks and the `http` and `https` links of the last answers, taken from the transcript. The newest answer comes first. The list holds at most 50 entries from the last 20 answers.

| Key | Action in the popup |
| --- | --- |
| Up, Down, k, j | Selects an entry. |
| PgUp, PgDn | Scrolls the preview. |
| Enter | Copies the selected text and closes. |
| Esc, q, F5 | Closes. |

Enter copies exactly the text of the preview. The preview marks a tab as `→`, spaces at the end of a line as `·`, the rest of a wrapped line with `↪` and a character that it cannot show as itself, such as a combining accent, as `U+…`. Control and format characters are removed, and the popup says how many. A text over 64 KiB is listed but cannot be copied.

F5 also works in the F9 host shell and in a child session's view. The text reaches your clipboard through OSC 52, so this works over SSH too, if your terminal accepts OSC 52. Read [the limits of copying](security/sessions.md#copying-with-f5) before you paste into a shell.

The popup has these limits:

- Code blocks inside block quotes are not listed.
- A link is left out when it is unclear where it ends, or when it has a backslash or a user name before the host.
- A badly indented fence in a list can make prose part of a code block.
- A terminal of 37 columns or fewer, or with very few lines, cannot copy. The popup asks for a larger window.

Before the first answer, or when the last answers hold no code block and no link, the popup shows a message instead. A session keeps the keys it started with, so one that started before your configuration had F5 gets it after a restart.

A long link also opens from the terminal with Shift+click, in Alacritty and in kitty.

## Pasting images

Ctrl+V in Claude's pane attaches the image in this machine's Wayland clipboard, also in `claude-meta` and in a child session's view. The host stores the image and the session gets its path, so the clipboard stays out of the jail. Over SSH, use [`claude-paste-image send`](commands.md#claude-paste-image).

- A clipboard without an image is pasted as usual. One that holds both text and an image gives the image.
- If the clipboard takes longer than 0.7 s to hand over the image, nothing is pasted. Press Ctrl+V again.
- Images can be PNG, JPEG, GIF or WebP, up to 16 MiB.
- Images are in `~/.local/state/claude-paste`. The first new image or session launch after 24 hours deletes them.

Every session's jail can read a stored image; see [the limits of pasting images](security/sessions.md#pasting-images).

## Host prompts

A host prompt shows in an attached terminal and moves to the one that attached last. With none attached it waits, within [`claude.jail.promptTimeout`](reference/home-manager.md#claudejailprompttimeout). A prompt taller than the terminal scrolls with the arrow and page keys, and you can approve it only once its last row is on screen. See [Host prompts](security/host-prompts.md#answering-a-prompt).

## Dialog mode

A `claude` or `claude-meta` gets no tmux of its own in these cases:

- `CLAUDE_PROMPT=dialog` is set, or `claude.jail.promptMode = "dialog"`.
- stdin, stdout or stderr is not a terminal.

It then ends with its terminal, is not listed, has no F5, F6, F7, F8 or F9, takes no image with Ctrl+V and does not show the notice of the reset offer. Child sessions always run in the task's tmux.

## When a start is refused

A session or job is refused in these cases:

- Its jail would get a path that is, contains or lies below `$XDG_RUNTIME_DIR`, such as a launch directory there.
- The root of the session, its repository or else the launch directory, is or contains your home directory or [`claude.projectsDir`](reference/home-manager.md#claudeprojectsdir).
- That root is, contains or lies below the records of tasks, `~/.local/state/claude-task`. Only the meta orchestrator starts there, in the directory of its task.
- That root is, contains or lies below the [records of jobs](jobs.md#records-and-logs), `~/.local/state/claude-job`.
- That root is, contains or lies below `~/.claude`, `~/.claude.json`, `~/.cache`, `~/.nix-profile`, `~/.local/state/nix` or a state directory of the host services, such as `~/.local/state/claude-gh` or `~/.local/state/claude-gateway`. Symlinks are followed, so a dotfiles repository that `~/.claude` links into is refused too.
- That root lies below `~/.config/git`. For a job, [more is refused](jobs.md#what-a-job-gets). See [Your host git configuration](security/git.md#your-host-git-configuration).
- An entry of `claude.jail.extraBindPaths` is, contains or lies below `claude.projectsDir`, the records of tasks or jobs, or one of the paths in the two cases above, or the target of a symlink at one of them. For a session, the target of `~/.config/git` is allowed.
- Its jail could read the [phrase file](unlocking.md#typing-the-password-on-the-approval-screen) of `claude.jail.unlockPhraseFile`.
- `~/.config/git` lies in the session root and is or passes through a symlink, as for a session started in `~/.config`.
