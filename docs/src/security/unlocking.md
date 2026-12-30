# Unlocking

These limits concern unlocking the SSH agent's keys: the F7 popup, the unlock screen titled `Vault locked`, and the programs behind them. [Unlocking the SSH agent](../unlocking.md) describes how to set them up and use them.

## What to do

- Type the password only on an unlock screen that shows your phrase, or in a popup you opened with F7, and only once it is visible. Press F7 again for every new try.
- Close the popup with Esc, and read what is below it before the next key.
- Change the phrase once a jail has seen it.
- Before you write the phrase file, end every session and job whose jail could read it, such as one started in the directory that will hold it.

## The phrase

A jail can draw the same screen as the unlock screen. Only your phrase tells them apart, and only when you look for it.

An approved `host-run` command can read the file.

The launcher checks that a jail cannot read the phrase file only when a session or a job starts. It refuses such a session or job afterwards, but a session that already runs in the directory where you then write the file can read it. The check also misses a second path to the same file, such as the source of a bind mount like `/persist`.

## Deny and silence

Deny, or Esc at the choice or in the password field, silences the whole session: it gets no further unlock screen, and its logins, signatures and `host-run` commands that need the vault fail. The silence ends once an unlock is seen, such as one by F7 or on another session's screen, and after 8 hours at the latest. An unlock elsewhere, such as in a host terminal, may go unseen. While `Unlocking…` shows and the request is still open, Esc does not deny but stops the unlock program. For a request that has ended, see [Where typed keys go](#where-typed-keys-go).

A jail that disconnects early can take its screen away before you can choose Deny, since Enter counts there only after a second without a key. If the Deny cannot be written, as on a full runtime directory, only the SSH agent filter or host command broker that showed the screen knows of it, so the other can ask again.

## Who can raise the screen or the notice

Any jail without a push approval can trigger [`claude.jail.sshAgentUnlock`](../reference/home-manager.md#claudejailsshagentunlock) by listing keys while the agent holds none. The F7 popup and a window of the program name no jail. The unlock screen of `claude.jail.unlockPhraseFile` does name it. In `auto` mode, unlocking then lets that jail sign without a prompt.

Under a push approval, asking for keys raises no unlock screen, and neither does a command approved ahead.

The notice `Keys locked: press F7, then type in the popup` can be forged. Any jail can raise it on all sessions, and it names none. It can stay for the whole `claude.jail.promptTimeout` although the command that caused it is gone.

When a listing is still waiting at the end of that timeout, the session's SSH agent filter starts no unlock program and shows no unlock screen, and so raises no notice, until keys were seen again. F7 still works.

When every caller left before the end of the timeout, the next listing after it starts the program again, once per timeout, or shows the screen again. A jail that lists and disconnects can therefore raise the notice or the screen over and over. From the second screen in a row that lost all its callers, and after one that closed while the unlock program still ran, the next screen waits at least 30 s, or a quarter of `claude.jail.promptTimeout` if that is less.

## Where typed keys go

Keys typed ahead, such as over a slow SSH link, can reach the pane: keys that arrive together with F7 go to whatever shows when the popup closes.

A jail sees keys appear in the agent, and with focus reporting also sees the popup open and close, so it can then draw a fake "wrong password" popup.

Keys typed after the popup has closed go to what is below it. A host prompt there waits for a new quiet second when tmux reports that the popup closed. tmux sends no such report while a second terminal shows the same session, and none into a child's view. A prompt below an open popup can expire. If the popup's program cannot start, your keys go to the pane.

Keys typed after the unlock screen has closed reach what shows next. A Deny at the choice closes it at once. Otherwise it closes by itself only after a time without a key:

- 1 second after an unlock, after an Esc in the password field, or when the request ends while the unlock program runs
- 3 seconds when the request ended at the choice
- 1 minute when it ended in the password field

When the request ends while the unlock program runs, the screen shows `Unlocking…`, the program goes on with the password you entered and Esc does not close the screen. When the request ends at the choice or in the password field, the screen says so and uses nothing you type. Esc closes either `This request has ended` notice at once.

A kill of the whole prompt program while you type the password is not covered: the rest of the keys reach what tmux shows next.

## The unlock program

The password passes through the configured program. From the unlock screen it also passes through tmux, the prompt program and a pipe to that program. The asterisks show its length.

The `claude.jail.sshAgentUnlock` program gets a cleared environment, because the `PATH` or `BASH_ENV` of the launching shell can point into a directory a jail can write.

Each start gets `HOME`, `USER`, `LANG`, `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME` and `GNUPGHOME`, and in addition:

| Started from | Additional variables |
| --- | --- |
| F7 | `TERM` |
| SSH agent filter | `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `DBUS_SESSION_BUS_ADDRESS`, `CLAUDE_UNLOCK_UNTIL` |
| Unlock screen, and the filter's try before it | `CLAUDE_UNLOCK_STDIN` |

## Approved host commands

An approved `host-run` command gets `CLAUDE_UNLOCK_UNTIL` and can send notices to the private tmux servers. With the unlock screen it also gets `CLAUDE_UNLOCK_PIPE`, so it can raise the screen with the text you approved, and it can record an unlock that never happened, which ends the silence of every session after a Deny.
