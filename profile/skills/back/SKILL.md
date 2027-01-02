---
name: back
description: Ends an away run, reports what it did and asks what is open. Use on /back.
disable-model-invocation: true
---

The user is back. End the run that `/away` started, report, and go on as a normal session. When `printenv CLAUDE_TASK_ROLE` prints `child`, stop and tell the user to press F11 and run `/back` in the meta session.

1. **End the run.** When an approved host command still runs, wait for its end, since the restart below would kill it. Load `CronList` and `CronDelete` through ToolSearch and delete the recurring task that continues the away run. Then end the approvals: run `rm -f /tmp/claude-approvals.json` and send the revokes. Skip the first revoke when `CLAUDE_SSH_FETCH_SOCK` is unset, the second when `CLAUDE_HOST_EXEC_SOCK` is empty, the third when `CLAUDE_TASK_SOCK` is unset or empty, and the fourth when `CLAUDE_GITHUB_MCP_SOCK` is unset or empty:

   ```sh
   "$GIT_SSH_COMMAND" --push-grant revoke
   ```

   ```sh
   host-run --grant '{"grant":"revoke"}'
   ```

   ```sh
   task-launch '{"revoke":{}}'
   ```

   ```sh
   claude-github revoke
   ```

   Each exits 0, also without an approval. When the third answers `malformed request`, the launcher is older than launch approvals and holds none. On any other nonzero status the approvals may still be in force, until their deadline or the end of this session: use none of them, tell the user the message, ask them to enter `/goal clear`, end this session and run `/back` in a new one, and stop.

   After the revokes, also when no away run is open, tell the user that every approval has ended, also one given before or without `/away`, and that the `pre-approve` skill requests them again when they want it. In a section "Approved ahead" of the plan file, replace the first line with `Approvals: ended by /back`, unless it says `not requested`.
2. **Get the dialogs back.** Take the first case that holds:
   - `/away` ran in this session and stopped before its step "Start": no run has begun. Say so and stop.
   - `printenv CLAUDE_AWAY` prints `1`: this session refuses every permission dialog and has no question tool, and only a restart changes that. Stop the running delegations and leave uncommitted changes in place. Write a handoff to this session's handoff file, as the session start named it, when that name ends in `--${CLAUDE_SESSION_ID}.md`, and in every other case to the path this command prints, run from the session's starting directory:

     ```sh
     printf '%s/pending/%s--%s.md\n' "${CLAUDE_HANDOFF_DIR:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}/handoffs}" "$(printf '%s' "$PWD" | tr -c 'A-Za-z0-9\n' '-')" '${CLAUDE_SESSION_ID}'
     ```

     It starts with `Session name: …`, has the line `Away: off` directly after it, and has no `Goal:` line, although a goal is active. It gives the plan file, the state of each package, the last reviewed commit, the pushes, host commands, job starts, launches, merges and workflow runs the run made, uncommitted changes, what the user has said since they returned, and as the next step: read `~/.claude/skills/back/SKILL.md` and go on at its step 3. Then end the turn; the session restarts.
   - This session made the run without a restart: tell the user to enter `/goal clear` when the goal is still active, and go on at step 3 with the plan file.
   - Otherwise this is a new session, after a crash or a reboot. Run this from the session's starting directory:

     ```sh
     slug=$(printf '%s' "$PWD" | tr -c 'A-Za-z0-9\n' '-')
     find "${CLAUDE_HANDOFF_DIR:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}/handoffs}/consumed" -maxdepth 1 -name "$slug--*.md" ! -name "$slug--*--*.md" \
       -exec grep -qiE '^Away:[[:space:]]*(until|off)' {} \; -printf '%T@ %p\n' | sort -n | tail -n 1 | cut -d' ' -f2-
     grep -l '^Away run: running' ~/.claude/plans/*.md "$CLAUDE_TASK_DIR/plan.md" 2>/dev/null | xargs -r -d '\n' ls -t | head -n 1
     ```

     The first path is the newest handoff of an away run here; it counts unless it says `Away: off`. The second is the newest plan file of a run that could not restart itself; it can belong to another directory, so ask the user which plan it was when you are not sure. Read what counts, set the `Approvals:` line of its plan file as in step 1, and go on at step 3. When nothing does, say that no away run is open here, and stop.

3. **Report.** Take the facts from the plan file, the report and `git log`, in a meta session from `task-status` and the children's `status.md`, and not from the handoff alone. Look up each design review with `status`, as the `design-review` skill describes, and list only an `open` one as waiting for the user. Report in this order:
   1. a failed switch or deploy, which state is known and which is not;
   2. what is done, with the commits, and which of them are not reviewed;
   3. what was pushed, merged, switched or deployed, and the workflow runs started;
   4. the decisions taken without the user, each with its alternatives and commit;
   5. what is held, and why.

   Then close the run, so that a later `/back` does not report it again: replace the `Away:` line of a crashed run's handoff with `Away: off`, and the line `Away run: running` in a plan file with `Away run: ended`.
4. **Settle what is open.**
   - Ask one question round, recommended answer first: confirm or reject each decision taken, then every held item. Each push, merge, workflow run, switch, deploy and host command needs its own yes. Then revert or rework each rejected decision.
   - In a meta session, write the answers for the children that still run. A child that has ended and still has work, one stopped for a switch included, needs a new launch: answer its open decisions as superseded, remove its `stop.md`, put the user's answers into a new brief and request the launch. A held push whose package is `parked`, or whose child has ended, needs such a brief too, with a new push package; when that child still runs, its session has to end first.
   - When a switch or deploy succeeded, offer to remove the `~/.deploy.*` directory it printed, through `host-run`.

   Then go on as a normal attended session. The run rules of the handoff no longer hold, and commits wait for the user to ask again.
