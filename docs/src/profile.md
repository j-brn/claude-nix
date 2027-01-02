# The profile

`homeModules.profile` is one person's working setup on top of `homeModules.default`: instructions, agents, skills, hooks, settings, plugins and mods. It sets `claude.enable` by default and `claude.task.enable`.

## Instructions

| Text | Where it applies |
| --- | --- |
| Global instructions, installed as `~/.claude/CLAUDE.md` | Every session. They cover working rules, commits and what the jail allows. |
| Orchestration rules | Added to the system prompt of main sessions: what to delegate and to which agent, and that you decide the tech stack and the architecture choices that are costly to change later. |
| Meta orchestrator and child session rules | Added on top for the sessions of a [task](tasks.md). |

## Agents

| Agent | What it does |
| --- | --- |
| `advisor` | Gives a second opinion on a conclusion or a plan. Read-only. |
| `architect` | Designs a change: options, recommendation and affected files. Read-only. |
| `architect-fallback` | Repeats a refused `architect` call. Read-only. |
| `challenger` | Reviews a design of the `architect` agent. Read-only. |
| `designer` | Writes a spec and mockups for a page or component, never project code. |
| `design-reviewer` | Judges how a page renders, from screenshots. Read-only. |
| `drone` | Makes fully specified mechanical edits. |
| `editor` | Makes a specified change and runs its checks. |
| `engineer` | Does work that needs judgment, such as a multi-file change or debugging. |
| `illustrator` | Draws logos, icons and illustrations as SVG files. |
| `illustration-reviewer` | Judges those graphics from renders. Read-only. |
| `reviewer` | Reviews a diff against standards and spec. Read-only. |
| `ponytail-reviewer` | Reviews a diff for over-engineering. Read-only. |
| `security-reviewer` | Reviews a diff for vulnerabilities. Read-only. |
| `plan-reviewer` | Checks the findings of a plan review against the repository. Read-only. |
| `scout` | Finds files, symbols, call sites and single facts. Read-only apart from graphify queries. |
| `ux-reviewer` | Walks a flow in a headless browser and reports where a person gets stuck. |
| `writer` | Writes commit messages, documentation and other prose. |

"Read-only" is an instruction to the agent. These agents have `Bash`, see [Guard hooks](security/guard-hooks.md).

Each preset picks a model and effort per agent from [`profile/routing.nix`](https://github.com/j-brn/claude-nix/blob/main/profile/routing.nix).

## Skills

"(you only)" marks a skill that runs only when you type its command.

| Skill | What it does |
| --- | --- |
| `away` | Prepares an [away run](away.md). (you only) |
| `back` | Ends an away run and reports. (you only) |
| `caveman` | Answers tersely. |
| `code-review` | Reviews changes against standards and spec. Replaces the bundled `/code-review`, which stays available as `/review`. |
| `codebase-design` | Gives the vocabulary for designing module interfaces. |
| `coding-standards` | Holds standards for Rust, Nix, Java, Kotlin, TypeScript and JavaScript, Go, PHP, Python and Bash. |
| `deep` | Raises the current turn to xhigh effort, in the main session. |
| `design` | Runs a design pipeline from brief to reviewed UI, with your approval at each stage. |
| `design-review` | Shows mockups and screenshots in your browser and collects your verdict. |
| `disk-and-worktrees` | Manages disk space and git worktrees. |
| `grill-me` | Interviews you to sharpen a plan or design. (you only) |
| `grilling` | Stress-tests a plan, decision or idea with questions. |
| `handoff` | Writes a handoff from which the next session starts. (you only) |
| `human-review` | Shows a diff in your browser and collects line comments, when you ask for it. |
| `humanizer` | Rewrites text that reads as AI-written. |
| `i-have-adhd` | Shapes output for a reader with ADHD. (you only) |
| `impeccable` | Designs, critiques and polishes frontends. |
| `implement` | Implements a spec or a set of tickets. (you only) |
| `improve-codebase-architecture` | Reports places to deepen modules, then works through one with you. (you only) |
| `limits` | Shows the limits of the gateway accounts, after a host prompt unless the usage report or statistics are on. (you only) |
| `meta` | Hands the work to a meta orchestrator and prints the `claude-meta` command. (you only) |
| `ponytail` | Keeps a change as small as solves the task. |
| `ponytail-review` | Reviews the quality of a change. |
| `pre-approve` | Has pushes, host commands, job starts, child launches, merges and workflow runs [approved ahead](approvals.md). |
| `prototype` | Builds a throwaway prototype to answer a design question. |
| `research` | Investigates a question from primary sources and reports with citations. |
| `tdd` | Develops test first. |
| `to-spec` | Turns the conversation into a spec on the issue tracker. (you only) |
| `to-tickets` | Splits a plan or spec into tickets. (you only) |
| `triage` | Works through issues and external pull requests. (you only) |
| `wayfinder` | Plans work too large for one session as tickets on the issue tracker. (you only) |
| `web-design-guidelines` | Checks UI code against the Web Interface Guidelines. |

The sources of the third-party skills are pinned in the flake; [`profile/skills.nix`](https://github.com/j-brn/claude-nix/blob/main/profile/skills.nix) shows which are patched.

## Hooks

| Hook | Effect |
| --- | --- |
| Delegate guard | The main session delegates changes to code, configuration and tests instead of editing them. |
| Coding standards | Gives a subagent the rules of a language on its first edit. |
| SSH reason guard | Denies a command that may prompt for SSH without `CLAUDE_SSH_REASON`. |
| Bash guard, on agents | Keeps delegated agents from committing, pushing, switching a system, deploying, writing to GitHub, running host commands and starting jobs. |
| Scratch guard, on `designer` and `ux-reviewer` | Limits the files they write to scratch directories. |
| Child git guard | Keeps a child session from stashing and from cleaning git data that worktrees share. |
| Context guard | Advises a handoff once the conversation passes 300000 tokens. |
| Handoff restart and resume | Restarts Claude from a written handoff. |
| Away retry | Starts a stopped [away run](away.md) or child session again. |
| Message time | Puts the time in front of each answer on the screen. Transcripts, `claude -p` output and your own messages get none. |
| Graphify update | Rebuilds the code graph in the background at session start. |
| Task session | At session start, also after resume, clear and compact, records which task a session belongs to, for the [usage statistics](usage-report.md#statistics). It writes an empty file `~/.claude/task-sessions/<task id>/<session id>`. In an interactive session it also writes the transcript's path to `~/.claude/copy/<jail unit>`, which [F5](sessions.md#copying-code-and-links) reads. Both kinds of file are deleted once older than 60 days. |
| Agent state | Lists a task session's running subagents and background commands. |
| Impeccable hook, on `editor` and `engineer` | Runs the impeccable design engine after an edit. |

The guards are guardrails, not a security boundary, see [Guard hooks](security/guard-hooks.md).

## Settings

The profile sets, among others:

- plan mode as the default permission mode
- deny rules for the built-in `Explore`, `Plan`, `general-purpose`, `claude`, `fork`, `statusline-setup` and `claude-code-guide` agents
- no Claude attribution in commits and pull requests
- its own status lines, the dark theme, the `Concise` output style and a 24-hour clock
- no plugin auto-updates, claude.ai MCP connectors, artifacts or workflows
- with [`claude.gh.enable`](github.md), permission rules that allow `gh` without a prompt and deny `gh extension`, `gh copilot` and `gh skill`, and instructions on how to use it
- with [`claude.githubMcp.enable`](github-mcp.md), a permission rule that allows the GitHub tools without a permission dialog, since the host asks for the writes

## Plugins, mods and tools

- The plugins `claude-mem` (memory across sessions) and `code-review`, both pinned by the flake. `~/.claude-mem` is writable in the jail.
- The mod `claude-router`, which applies the model and effort of each agent.
- The mod `claude-agent-view`, which tells the meta task's launcher whether a child shows its main session or an agent's transcript, see [The `view` state and nudges](tasks.md#the-view-state-and-nudges).
- The Context7 MCP server, a remote service for library documentation, and a headless Playwright MCP server for the design agents.
- Language servers for Rust, Nix, Java, Kotlin, TypeScript and JavaScript, Go, PHP, Python and Bash.
- [`graphify`](commands.md#tools-in-the-jail), and `graphify-out/` in git's ignore list where `programs.git.enable` is on.

## Change or switch off parts

There is no option per agent, skill or hook. To leave the whole profile out, import `homeModules.default` instead. That also gives up the guard hooks.

The switch does not clean up. The keys that the profile wrote into `~/.claude/settings.json` stay, among them `hooks`, `permissions` and `env`, because `homeModules.default` rewrites only the keys you set in `claude.settings`. Remove them by hand; [Getting started](getting-started.md#existing-claude-code-settings) lists them. A `model` key that the profile put into a new file stays too, and so does `~/.claude/CLAUDE.md`.

A single value that the profile sets can be overridden with `lib.mkForce`:

```nix
{ lib, ... }: {
  claude.task.enable = lib.mkForce false;
  claude.settings.theme = lib.mkForce "light";
  claude.settings.permissions.defaultMode = lib.mkForce "default";
}
```

[`claude.settings`](reference/home-manager.md#claudesettings) replaces its top-level keys in `~/.claude/settings.json` on every activation, so an edit of those keys in the file does not last. `programs.claude-code.context` holds the global instructions. You can replace them only as a whole, with `lib.mkForce`; a second definition, also with `lib.mkAfter`, fails the evaluation. A replacement drops rules that no hook enforces, such as committing or deploying only when asked. To add rules of your own, use `programs.claude-code.rules.<name>` instead, which writes `~/.claude/rules/<name>.md`.

To let the main session edit code itself, start it with `CLAUDE_MAIN_EDITS=allow claude`.
