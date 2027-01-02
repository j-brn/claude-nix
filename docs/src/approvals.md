# Approvals ahead

You can approve pushes, host commands, job starts and child launches on the host before they are due. What you approve then runs without another yes and without a host prompt, up to its number and until the deadline. `/pre-approve` and `/away` are skills of the [profile](profile.md) that request these approvals.

Read [the security limits](security/away.md) before you approve anything ahead.

## Ask for approvals

`/pre-approve [<duration>] [<what to approve>]` runs in a plain or meta session. The session lists the entries and sends the requests. You get up to three host prompts: one for pushes, one for host commands and jobs, and one for launches in a meta session.

Planning uses it too. When a plan has such a step, the session asks what to approve and writes it into the plan as the section "Approved ahead". It sends the requests after you approve the plan.

A session's instructions let it send requests only on `/pre-approve`, on `/away` or for that section of an approved plan. A child session requests nothing; its meta session does. During an [away run](away.md), `/pre-approve` requests nothing, so run `/back` first.

## What you can approve

| Kind | Entry | Entries per request | Session |
| --- | --- | --- | --- |
| Push to an existing branch | host, path, branch, 1 to 9 pushes | 8 pushes of both kinds | plain, meta |
| Push that creates a branch | host, path, branch, `new` for one push | as above | plain |
| Host command | exact text, directory, 1 to 9 runs | 4 | plain, meta |
| Job start | job name, exact command, directory, 1 to 9 starts | 4, each name once | plain |
| Child launch | repository, line, preset, 1 to 9 launches | 8 | meta |

One branch can have a `new` entry and a numbered entry, for the push that creates it and the later ones.

The skill offers no force push, tag, branch deletion or SSH login as another user. It offers no command that handles a secret or destroys data, and no tool whose plan you have to read first, such as `tofu`. These are instructions to the session, so read what the prompt lists.

## Modes

Each request names a mode. `/away` uses `away`, every other request `attended`. The last sentence of the host prompt says which one it is.

| | `attended` | `away` |
| --- | --- | --- |
| Duration | 12 h unless you name another, at most 24 h | set by [`/away`](away.md), at most 24 h |
| Not listed, used up or past the deadline | asks and prompts as without an approval | refused, until the revoke |
| A tag, a deletion, several branches in one push, or a branch without a push left, in a repository with a listed push left | refused with `not approved ahead` | refused |

The host enforces only the 24 h limit. The skills choose the mode and the duration, so check both in the host prompt.

After `not approved ahead`, the session asks you and repeats the push with `CLAUDE_SSH_FETCH_SOCK=` in front, which brings the login prompt.

## How long an approval lasts

Pushes, host commands with jobs, and launches each have their own approval. A granted request replaces the `attended` approval of its kind, numbers and deadline included. A denied one leaves the old approval in force. While an `away` approval exists, the host refuses every new request of its kind.

A request without entries needs no prompt. It replaces an `attended` approval at once.

Approvals survive the restart at a handoff and end with the session. `/back` revokes all of them, also those given before or without `/away`.

The session keeps what the host granted, with mode and deadline, in a file in the jail's private `/tmp`, which no other jail can write. After a restart, it counts an entry as approved only when that file lists it, and otherwise asks as without an approval.

## When a session uses one

The rules let a session use an approved push only when every commit it publishes passed the quality gate, the tests pass, no commit holds a secret and none rests on a decision you have not seen. During an away run, you can allow commits that rest on one. A force push, and a push you said yes to once, runs with `CLAUDE_SSH_FETCH_SOCK=` in front. The host then asks, or refuses it under an `away` approval, and no approval is used.

An approved push or host command that needs locked SSH keys fails instead of waiting for them, and the host command has then used up a run. Unlock with F7.

A job start fails while a job of that name runs, and is not counted. A job start or launch that fails later, also a start while a job of that name is still launching, has used up one.

A launch request starts without a prompt only when every entry in it is listed with a launch left, and no job and no session of another task runs in the repositories. Otherwise the whole request prompts, or in `away` mode is refused with `not approved ahead`. A preset that is left out and the default preset named are different entries.

## Request forms

The skills send these for you. All of them work inside the jail.

### Pushes

```sh
"$GIT_SSH_COMMAND" --push-grant attended|away <minutes> [<host> <path> <branch> <pushes>|new]...
"$GIT_SSH_COMMAND" --push-grant revoke
```

A request takes 1 to 1440 minutes. Name the host as in `claude.jail.knownHosts`. `new` is refused in a task. A push approval needs the git relay, see [`CLAUDE_SSH_FETCH`](launch-variables.md).

### Host commands and jobs

`host-run --grant '<json>'` takes one line with one of these:

```json
{"grant":"request","mode":"attended|away","minutes":…,"reason":"…","commands":[{"cmd":"…","cwd":"…","runs":…}],"jobs":[{"name":"…","cmd":"…","cwd":"…","runs":…}]}
{"grant":"revoke"}
```

`mode` is required. Only `jobs` can be left out; without commands, send `"commands":[]`. The reason is 10 to 120 printable ASCII characters. A request takes 1 to 1440 minutes, and the whole of it at most 4096 bytes.

### Launches

In a meta session, `task-launch '<json>'` takes one of these:

```json
{"grant":{"mode":"attended|away","minutes":…,"launches":[{"repo":"…","line":"…","preset":"…","count":…}]}}
{"revoke":{}}
```

A request takes 1 to 1440 minutes, and the whole of it at most 4096 bytes. `line` and `preset` can be left out.
