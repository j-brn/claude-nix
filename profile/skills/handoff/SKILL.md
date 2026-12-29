---
name: handoff
description: Write a handoff of the current conversation for the next session, which the session loop then starts. Use on /handoff.
argument-hint: "What will the next session be used for?"
disable-model-invocation: true
---

Write a handoff in the form the Handoffs section of your instructions describes. If the user passed arguments, treat them as what the next session will focus on and tailor the handoff to it. Where the work is committed, name the last reviewed commit even when nothing after it is waiting for review.

Outside plan mode, write it to this session's handoff file, as the session start named it, when that name ends in `--${CLAUDE_SESSION_ID}.md`, and in every other case to the path this command prints, run from the session's starting directory:

```sh
printf '%s/pending/%s--%s.md\n' "${CLAUDE_HANDOFF_DIR:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}/handoffs}" "$(printf '%s' "$PWD" | tr -c 'A-Za-z0-9\n' '-')" '${CLAUDE_SESSION_ID}'
```

Then end your turn with one line. When `CLAUDE_HANDOFF_LOOP_PID` is set, say the handoff is written; the session restarts and is pointed at the file. Otherwise give the user the handoff's path and tell them to start a new claude session in this directory, where it is loaded automatically.

In plan mode that file cannot be written. Put the handoff into the plan file instead, and end your turn by giving the user the plan file's path and telling them to start a new claude session in this directory with it.
