# Away runs

An away run works on while you are gone. `/away` and `/back` are skills of the [profile](profile.md) for a `claude` or `claude-meta` session.

## Start and end

`/away [<duration>|until <time>] [<extra work>]` runs in a session in `auto` mode. It checks the machine, asks every open question, has pushes and host commands approved ahead, with at most one host prompt for each of the two, and restarts the session to work without you. Leave once it says "You can leave now".

`/back` ends that run, revokes the approvals, reports what was done and what was held, and asks what is open.

## While you are away

While an approval is in place, what it lists runs without a prompt.

| Approval | What else changes |
| --- | --- |
| Push approval | Every other SSH login of the session or task fails at once, apart from reads through the git relay. |
| Host command approval | Every other `host-run` and every `jail-job start` of the session or task fails at once. |

Both last until `/back` revokes them or the session ends, also past their deadline. After the deadline nothing listed runs either.

With the profile, child sessions, and away runs once `/away` has restarted the session, refuse a command that would raise a permission dialog. When a usage limit or an outage stops a child session or an away run before it has set its recurring task, a hook starts it again after 15 minutes.

Read [the limits of away runs](security/away.md) before you leave one running.

## Approvals ahead

`/away` requests these approvals for you. The commands work inside the jail.

### Host commands

`host-run --grant '<json>'` works inside a plain or meta session. One host prompt approves the commands, or the call revokes the approval. The JSON is one of these:

```json
{"grant":"request","minutes":…,"reason":"…","commands":[{"cmd":"…","cwd":"…","runs":…}]}
{"grant":"revoke"}
```

A request takes 1 to 1440 minutes, up to 4 commands and 1 to 9 runs each.

### Pushes

```sh
"$GIT_SSH_COMMAND" --push-grant request <minutes> (<host> <path> <branch> <pushes>)...
"$GIT_SSH_COMMAND" --push-grant revoke
```

This too works inside a plain or meta session, with one host prompt. A request takes 1 to 1440 minutes, up to 8 branches and 1 to 9 pushes each. Name the host as in `claude.jail.knownHosts`. A push approval needs the git relay, see [`CLAUDE_SSH_FETCH`](launch-variables.md).
