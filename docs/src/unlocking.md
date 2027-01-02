# Unlocking the SSH agent

## F7

With [`claude.jail.sshAgentUnlock`](reference/home-manager.md#claudejailsshagentunlock) set, F7 runs that program on the host in a popup to unlock the SSH agent's keys, also over SSH. It works in the F9 host shell and in a child session's view too. Once the program has ended, Esc closes the popup. Without the option, F7 goes to the pane.

A program that waits for the unlock can show `Keys locked: press F7, then type in the popup` on the sessions' terminals.

## Typing the password on the approval screen

With [`claude.jail.unlockPhraseFile`](reference/home-manager.md#claudejailunlockphrasefile) set too, you can also type the password of the vault on the approval screen of a session. The vault is the store that holds your SSH keys, such as a password manager's database. The program of `sshAgentUnlock` must then read the password from stdin, as that option's description says.

To set it up:

1. End every session and job whose jail could read the file, such as one started in the directory that will hold it. The launcher refuses such a session or job afterwards, but checks only at its start.
2. Write a phrase of your own into the file, one line of 1 to 200 printable ASCII characters, and give it mode `0600`.
3. Set the option to the file's path, below your home directory or `/run/`.

Read [the limits of unlocking](security/unlocking.md#what-to-do) before you use it.

## The approval screen

The screen, titled `Vault locked`, comes up in two cases:

- A session asks for SSH keys and the vault is locked.
- An approved `host-run` command waits for the vault.

It shows your phrase, the jail that asks and what for, and the choice Unlock or Deny.

> [!WARNING]
> Type the password only when the screen shows your phrase.

Unlock opens a masked field, where Enter unlocks, Ctrl-U clears and Esc denies. After an unlock the screen closes once no key has come for a second.

If the request ends at the choice or in the password field, the screen says so, uses nothing you type, and closes on Esc or after a while without a key. Once you have pressed Enter on the password, the unlock goes on even if the request ends.

Under an `away` [push approval](approvals.md), asking for keys raises no screen. A push or command approved ahead raises none either, see [When a session uses one](approvals.md#when-a-session-uses-one).

## Deny

Deny, or Esc at the choice or in the password field, silences the whole session, so that its logins, signatures and `host-run` commands that need the vault fail until an unlock is seen, and for 8 hours at most. See [the limits of unlocking](security/unlocking.md#deny-and-silence).

## When no screen appears

F7 keeps working with the phrase file set. A `host-run` command that needs the vault later than [`claude.jail.promptTimeout`](reference/home-manager.md#claudejailprompttimeout) after its request gets no screen.

Unlocking works as it does without `unlockPhraseFile` in these cases:

- there is no usable phrase file
- the session does not run in tmux
- `CLAUDE_PROMPT=dialog` is set
- tmux fails

In tmux with no terminal attached, the screen waits for one until the timeout.
