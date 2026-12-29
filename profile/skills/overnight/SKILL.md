---
name: overnight
description: Keeps the session working unattended by writing the remaining work packages into a handoff with a goal, so the session restarts under /goal. Use when the user leaves the session to work unattended.
disable-model-invocation: true
---

Run only in `auto` mode, since the restart keeps the mode. Stop before writing anything otherwise, and tell the user to switch to `auto` and run `/overnight` again. Plan mode: the handoff goes into the plan file and restarts nothing. `default` and `acceptEdits`: Bash still prompts and the run stalls. `bypassPermissions`: it turns off the auto-mode classifier and every guard with it.

The user launches the run with `CLAUDE_SSH_AGENT=auto`; otherwise signed commits fail after the @promptTimeout@ s prompt. When `CLAUDE_SSH_FETCH_SOCK` is set, the git read relay is active and serves a read-only fetch without a login prompt when the git binary runs it as user `git` over protocol 2, from a host that `claude.jail.knownHosts` lists by its plain name, or as `[host]:port` for that port, without git LFS; `git remote get-url <remote>` shows the URL. A tool that uses libgit2, such as cargo, and a container do not go through the relay. Every login over SSH still prompts in auto mode: a push, plain `ssh`, a read the relay declines or never sees, and every SSH fetch while the relay is off. An unattended run stalls @promptTimeout@ s on such a login and fails, so do not start a login during the run, and when unsure whether the relay serves a fetch, do not fetch. A fetch whose URL `git remote get-url <remote>` prints as `https://`, as `claude.jail.httpsFetch` gives for its owners, needs no login; a private repository there fails at once instead of asking.

Do not call `host-run` or `jail-job start` during the run: nobody answers their prompt, and the call fails after at most @promptTimeout@ s. Park every step that needs the host, and long work that must outlive the session and so needs a new job, under "For the morning". `jail-job list`, `logs` and `stop` open no prompt; stop only a job this run was asked to stop. The user may launch with `CLAUDE_HOST_EXEC=off`, which leaves the session without the socket.

1. Find every blocker and open decision in the current work: the plan file, a pending handoff, failing checks. Settle only what the code or the plan answers, and record the answer in the plan. Park every other decision, including design decisions without a basis, under "For the morning" in the plan file, and skip it. Always park anything destructive or hard to reverse, push, deploy, `nixos-rebuild switch` and secrets.
2. Write the remaining work packages into the plan file in order, each with its checks. Add no scope beyond the task.
3. Write the goal on one line that names only those work packages and grants nothing beyond them, for example: every work package in `<plan path>` is committed and reviewed with passing checks or listed under "For the morning", and the final report is written. Before finishing, print the package status and `git log --oneline` for the run, so the evaluator sees them in the transcript.
4. Check whether the session can restart itself: `printenv CLAUDE_HANDOFF_LOOP_PID`. It can when `CLAUDE_HANDOFF_LOOP_PID` is set.
5. If it can, write the handoff to this session's handoff file, as the session start named it, when that name ends in `--${CLAUDE_SESSION_ID}.md`, and in every other case to the path this command prints, run from the session's starting directory. Then stop. The Stop hook restarts the session under `/goal <condition>`.

   ```sh
   printf '%s/pending/%s--%s.md\n' "${CLAUDE_HANDOFF_DIR:-${CLAUDE_CONFIG_DIR:-$HOME/.claude}/handoffs}" "$(printf '%s' "$PWD" | tr -c 'A-Za-z0-9\n' '-')" '${CLAUDE_SESSION_ID}'
   ```

   The restarted session sees only `/goal <condition>` and the handoff, so the handoff carries everything, compressed, for a reader with no memory of this session. It starts with `Session name: …`, then gives:
   - the plan file path;
   - what is done, with evidence, and the last reviewed commit;
   - the remaining work packages, in order;
   - the run rules, in its own words: never ask or wait for input and never use AskUserQuestion; when blocked, park the item and move on; commit each package locally once the narrow tests of the code it touched pass, staging files by explicit path; review everything since the last reviewed commit as one range, with the reviewers of the quality gate and one full test run, at the end of a phase or at about 800 changed lines, moved lines not counted, and before the run ends; keep the last reviewed commit and the commits not reviewed yet under "For the morning" in the plan file, updated after each commit and each review, since a run can end early; do not repeat a full test run while its inputs are unchanged; fold fixes into commits nobody else has seen with `git rebase --autosquash`, and make any other fix a new commit, also every fix while uncommitted changes to tracked files must stay; when a confirmed security finding cannot be fixed, revert the commit and park the package; a revert leaves a committed secret in history, so fold its removal into the commit that added it, or, when that may not or cannot be rewritten, name the commit and file that hold it, never the value, under "For the morning", so the user can revoke it; no push, deploy, switch or secrets; any commit restriction the user gave, close to their words; this is an `/overnight` run, and every later handoff of the run copies these run rules; the run ends when the goal is met, and after that commits wait for the user to ask again;
   - that "For the morning" and the final report are sections of the plan file;
   - no secrets;
   - `Goal: <condition>` as the last line.

   If it cannot, print the exact `/goal <condition>` line first, say that the session stops at the end of the turn unless the user pastes it, then work the packages under the same run rules.
