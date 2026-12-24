---
name: meta
description: Hand the current work to a meta orchestrator when it turns out to need a change in another repository. Writes a handoff and prints the claude-meta command. Use on /meta.
argument-hint: "<task> [<path of the other repository>...]"
disable-model-invocation: true
---

The arguments are the task name and, optionally, the absolute paths of the other repositories the work needs. This session cannot see those repositories, so the paths come from the user. Stop and show the usage `/meta <task> [<path of the other repository>...]` when the task name does not match `[a-z0-9][a-z0-9-]{0,31}`.

In plan mode, stop before writing anything and tell the user to leave plan mode and run `/meta` again.

Otherwise write a handoff in the form the Handoffs section of your instructions describes to `$HOME/.claude/handoffs/meta/<task>.md`. It names this repository's root and gives the work done, with evidence; the work left; the newly found need in other repositories; and the state of this repository's working tree, including uncommitted changes. This is not the session's own pending handoff, so the session does not restart. Outside `auto` and `acceptEdits` the write asks for permission once.

Then print this command, with absolute paths and this repository's root as `<this repo>`:

```sh
claude-meta <task> <this repo> <other repo>... --from <handoff path>
```

Without paths, print `claude-meta <task> --from <handoff path>` instead; the task is a discovery task, whose meta orchestrator proposes the repositories.

Tell the user to exit this session and then run the command in a terminal on the host: a live session in this repository would make the launcher refuse the child session for it. Do no further work in this session; the work left moves to a child session.
