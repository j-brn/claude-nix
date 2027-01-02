# claude-nix

A Nix flake that runs Claude Code inside a sandbox, the jail, on NixOS with Home Manager.
The jail is configured through `claude.*` options. [SECURITY.md](SECURITY.md) lists what it does not protect against.

## Flake outputs

- `homeModules.default`: the jailed `claude` and its host services.
- `homeModules.profile`: the same, plus instructions, agents, skills, hooks and settings. A hook puts the time in front of each answer on the screen; transcripts, `claude -p` output and your own messages get none. Among the agents, `illustrator` draws logos, icons and illustrations as SVG files and `illustration-reviewer` judges them from renders.
- `nixosModules.default`: the egress filter and the rootless docker daemon.
- `nixosModules.usage-hub`: the [usage service](#usage-service), `services.claude-usage-hub`. It does not need `claude.enable`, and it sets `package` to this flake's `claude-usage-hub`.
- `nixosModules.review-relay`: the [review relay](#review-relay), `services.claude-review-relay`. It does not need `claude.enable`, and it sets `package` to this flake's `claude-review-relay`.
- `packages`, `checks` and `devShells` for `x86_64-linux`. `claude-usage-dashboard` among the packages is the [Grafana dashboard](#dashboard).
- `lib.crane-cargo.x86_64-linux`: the build plan and compiled bases that the `crane-cargo` command reads.

The home module needs the NixOS module, which provides the egress filter.
Your user must be in the groups `claude-net` and `claude-docker`; without them the jail has no network and no docker. A user manager that keeps running, for example through linger, has the new groups only after it restarts.
Keep your user and its groups out of `nix.settings.trusted-users`, since the jail reaches the Nix daemon as your user.
The gateway needs Linux 6.12 or newer with Landlock active, which NixOS has by default. The NixOS module checks this; with the home module alone, the gateway's units fail at their start instead.

## Commands

- `claude`: starts Claude Code in the jail.
- `claude-meta [<task> [<repo>...]]`: starts a task across several repositories; `--from <handoff>` plans from a handoff, `--list` lists tasks, `--clear` deletes finished ones (needs `claude.task.enable`, which the profile sets).
- `claude-attach [<word>]`, `claude-attach <task> <session>`: lists the running sessions, also over SSH, and attaches to the number you enter. It also lists the jobs of all repositories; a job's number follows its log, and Ctrl-C returns to the list while the job goes on. `<word>`, the start of a repository, task or job name, or a task id or socket pid, narrows the list, and a single running session or job opens at once. `prompt` marks a session where a host prompt waits; `working` and `idle` are guesses.
- `claude-paste-image send <host>`: run on the machine you sit at, by hand or from a hotkey, for a session you reach over SSH. It stores the image in your clipboard on `<host>` and puts its path into your local clipboard, to paste as text. It needs claude-nix on both machines, a `claude` started once on `<host>` and an SSH login that asks for nothing (`BatchMode`).
- `claude-gateway login [claude|codex|antigravity|kimi|kimi-ai|xai]`: signs the model gateway in to a provider, `claude` by default. It writes the account file anew, so keys you set there by hand, such as `disabled`, are gone after a renewal.
- `claude-gateway usage`: prints account limits and the usage resets of Claude accounts.
- `claude-gateway reset <account> [<grant>]`: uses up one usage reset for good, after you confirm it in a terminal. `<account>` is the account name `usage` shows, or an email that only one account has.
- `claude-gateway key`: creates the gateway's client key without a login. It also replaces a key file that is malformed, a link, or has a second hard link. After it replaced the key of a running gateway, run `systemctl --user try-restart claude-gateway`, or the gateway refuses new sessions.
- `claude-gateway watch`: reads the account limits once and writes the report, as the timer of `claude.gateway.watch.enable` does.
- `claude-gateway offer`: in a host terminal, shows the usage resets that help now and uses the one you pick, as F6 does.
- `claude-gateway stats [today|7d|30d|all] [--by account|model|project]`: prints the [token statistics](#usage-report-reset-offer-and-statistics), of 7 days by default. Without `--by` there is a table for each of the three.
- `agent-sweep [--dry-run] <dir>`: reclaims disk space from idle worktrees and unused cargo output under `<dir>`; a timer also runs it hourly on `claude.projectsDir`. It leaves the repository of a running job or an open session alone ([Jobs](#jobs)).
- `host-run --reason '<what it does and what for>' '<command>'`: inside the jail, runs a command on the host after you approve it; the reason is 10 to 120 printable ASCII characters.
- `host-run --grant '<json>'`: inside a plain or meta session, approves commands ahead with one host prompt, or revokes that. The JSON is `{"grant":"request","minutes":…,"reason":"…","commands":[{"cmd":"…","cwd":"…","runs":…}]}` or `{"grant":"revoke"}`, with 1 to 1440 minutes, up to 4 commands and 1 to 9 runs each.
- `"$GIT_SSH_COMMAND" --push-grant request <minutes> (<host> <path> <branch> <pushes>)...` and `"$GIT_SSH_COMMAND" --push-grant revoke`: the same for pushes, with up to 8 branches and 1 to 9 pushes each. The host is named as in `claude.jail.knownHosts`.
- `/away [<duration>|until <time>] [<extra work>]`: a skill of the profile for a `claude` or `claude-meta` session in `auto` mode. It checks the machine, asks every open question, has pushes and host commands approved ahead, with at most one host prompt for each of the two, and restarts the session to work without you. Leave once it says "You can leave now".
- `/back`: ends that run, revokes the approvals, reports what was done and what was held, and asks what is open.
- `jail-job start --name <name> --reason '<what it does and what for>' '<command>'`, `jail-job list`, `jail-job logs <name> [-n N]`, `jail-job stop <name>`: inside the jail, runs work that outlives the session, such as a model training, after you approve `start` on the host ([Jobs](#jobs)).
- `python3`: inside the jail and in a job, a Python without packages, last on `PATH`, so one from your profile or a dev shell wins.
- `ssh`, `scp`, `sftp`, `rsync`: inside the jail, log in as any user to a host in `claude.jail.knownHosts`. You approve each login, and a hook asks the session for a reason in `CLAUDE_SSH_REASON`.
- `graphify`: queries a graph of the repository, which the profile builds in `graphify-out/` in the background at session start; git ignores it only where `programs.git.enable` is on.

## Sessions

A `claude` or `claude-meta` started in a terminal runs in a private tmux.

- F8, a closed window or a lost connection leaves the session running, with Claude and its host services, until Claude exits. This includes a `claude-meta` still at its first question. To survive an SSH logout, logind's `KillUserProcesses` must be off, as it is by default on NixOS; linger alone is not enough.
- F9 opens a host shell, which is not jailed, below Claude, and then switches between the two; `exit` closes it, and so does the end of Claude. It starts in the launch directory with your shell configuration, so opening it can already run code the jail left there ([SECURITY.md](SECURITY.md)). If that directory was moved or replaced by a symlink, the shell starts in your home directory and says so. Under 100 columns one of them fills the window. A click selects a pane.
- With `claude.jail.sshAgentUnlock` set, F7 runs that program on the host in a popup, to unlock the SSH agent's keys, also over SSH. It works in the F9 shell and in a child's view too. Once the program has ended, Esc closes the popup. Without the option, F7 goes to the pane. A program that waits for the unlock can show `Keys locked: press F7, then type in the popup` on the sessions' terminals.
- With `claude.jail.unlockPhraseFile` set too, you can also type the vault's password on the approval screen of a session. The program of `sshAgentUnlock` must then read it from stdin, as that option's description says. To set it up:
  1. End every session and job whose jail could read the file, such as one started in the directory that will hold it. The launcher refuses such a session or job afterwards, but checks only at its start.
  2. Write a phrase of your own into the file, one line of 1 to 200 printable ASCII characters, and give it mode `0600`.
  3. Set the option to its path, below your home directory or `/run/`.
- That screen, titled `Vault locked`, comes when a session asks for SSH keys and the vault is locked, or when an approved `host-run` command waits for the vault. It shows your phrase, the jail that asks and what for, and the choice Unlock or Deny. Unlock opens a masked field, where Enter unlocks, Ctrl-U clears and Esc denies. Type the password only when the screen shows your phrase. Under a push approval, asking for keys raises no screen, and neither does a command approved ahead. After an unlock it closes once no key has come for a second. If the request ends at the choice or in the password field, the screen says so, uses nothing you type, and closes on Esc or after a while without a key. Once you have pressed Enter on the password, the unlock goes on even if the request ends.
- Deny, or Esc at the choice or in the password field, silences the whole session: it gets no further unlock screen, and its logins, signatures and `host-run` commands that need the vault fail. The silence ends once an unlock is seen, such as one by F7 or on another session's screen, and after 8 hours at the latest. An unlock elsewhere, such as in a host terminal, may go unseen. While `Unlocking…` shows, Esc does not deny but stops the unlock program.
- F7 stays. A `host-run` command that needs the vault later than `claude.jail.promptTimeout` after its request gets no screen. Without a usable phrase file, in a session that does not run in tmux, with `CLAUDE_PROMPT=dialog` or when tmux fails, unlocking works as it does without the option. In tmux with no terminal attached, the screen waits for one until the timeout.
- In `claude-meta`, F10 shows or hides the task panel, F12 steps through the child sessions and F11 returns. F9 in a child's view opens that child's shell.
- A child shows `view` in the meta task's strip, panel and `task-status` while it displays an agent's transcript or Claude Code's agents screen (Left on an empty prompt) instead of its own session. The meta session does not type into it then, so a nudge, the `continue` for an idle child, is refused. Nudges need the profile (`homeModules.profile`), whose mod reports the view; without it every nudge is refused.
- Another state, such as `prompt` or `waiting`, may show instead of `view`.
- Once the agents screen was opened in a child, it is not nudged until its session restarts, and an agent's transcript opened there no longer shows `view`.
- Ctrl+V in Claude's pane attaches the image in this machine's Wayland clipboard, also in `claude-meta` and in a child's view. The host stores the image and the session gets its path, so the clipboard stays out of the jail. Over SSH, use [`claude-paste-image send`](#commands).
- A clipboard without an image is pasted as before; one that holds both text and an image gives the image.
- If the clipboard takes longer than 0.7 s to hand over the image, nothing is pasted: press Ctrl+V again.
- Images can be PNG, JPEG, GIF or WebP up to 16 MiB. They are in `~/.local/state/claude-paste`, and the first new image or session launch after 24 hours deletes them.
- A host prompt shows in an attached terminal and moves to the one that attached last. With none attached it waits, within `claude.jail.promptTimeout`. A prompt taller than the terminal scrolls with the arrow and page keys, and can be approved only once its last row is on screen.

With `CLAUDE_PROMPT=dialog` or `claude.jail.promptMode = "dialog"`, or when stdin, stdout or stderr is not a terminal, a `claude` or `claude-meta` gets no tmux of its own: it ends with its terminal, is not listed, has no F6, F7, F8 or F9, takes no image with Ctrl+V and does not show the notice of the reset offer. Child sessions always run in the task's tmux.

While an approval of `/away` is in place, what it lists runs without a prompt. A push approval makes every other SSH login of the session or task fail at once, apart from reads through the git relay. A host command approval does the same to every other `host-run` and to `jail-job start`. Both last until `/back` revokes them or the session ends, also past their deadline, after which nothing listed runs either.

With the profile, child sessions, and away runs once `/away` has restarted the session, refuse a command that would raise a permission dialog. When a usage limit or an outage stops a child session or an away run before it has set its recurring task, a hook starts it again after 15 minutes.

A session or job is refused when its jail would get a path that is, contains or lies below `$XDG_RUNTIME_DIR`, such as a launch directory there. It is also refused when `~/.config/git` lies in the session root and is or passes through a symlink, as for a session started in `~/.config`. A child session is refused unless `CLAUDE_BIND_RO` lists exactly one task directory.

Child sessions of several tasks can work in one repository at once, each in a git worktree of its task, `.claude/worktrees/<task>`. The launch prompt names the other tasks that run there. Uncommitted changes in the main checkout do not stop them, but a normal session open in the repository still refuses a child launch. After a push, the child fast-forwards the main checkout when it can. The task's report lists the worktrees and branches named after the task that stay behind. `agent-sweep` removes clean and merged worktrees, but no branches.

## Jobs

A job is a command in a jail of its own that keeps running after its session has ended. There is no restart and no queue. A job does not survive a reboot, and survives your logout only with linger.

- It starts in the current directory, after a host prompt, and `start` returns once it runs with its network. A name is 1 to 32 of `a-z`, `0-9` and `-`, not starting with `-`; the command is one line of up to 1000 printable ASCII characters. The prompt, the job's record and the journal show the command, so put no secret in it.
- It gets the repository with a read-only `.git` (no commit, no fetch), the jail's `~/.cache`, `claude.jail.extraBindPaths` except entries that overlap `~/.claude-mem`, `/nix`, docker, the filtered network, `claude.jail.env` and `passEnv`, and the GPU when the session has it. An `LD_*` variable of `passEnv` is always empty in a job; put such a value into the command itself (e.g. `LD_LIBRARY_PATH=… python train.py`). Programs found only through `~/.nix-profile` are missing in a job. It has no terminal, `~/.claude`, `~/.claude.json`, SSH agent, `host-run` or gateway key.
- It ends with its command, and processes the command leaves behind are then killed at once; or on `stop`: every process gets SIGTERM, and SIGKILL after 120 s. The program needs its own SIGTERM handler to save its state. A stopped job normally shows `exited 143`; a program started with `exec`, or a command with its own TERM trap, that ends with 0 after `stop` shows `unknown`, since systemd unloads the unit.
- `list`, `logs` and `stop` cover the jobs of this repository, meaning of the directory the session's jail is rooted in, so a worktree counts separately; `stop` needs no prompt. `logs` prints the last 40 lines, at most 200 and 16 KiB. A name is free again once its job has ended, and then means the newest job of that name.
- Meta and child sessions cannot use `jail-job`, and `CLAUDE_HOST_EXEC=off` turns it off. A child session can start in a repository where a job runs; the launch prompt names the job. A child launch is refused when a job starts while its launch prompt is open, and can be requested again.
- When a session ends, it names the jobs of its repository that still run. Records and logs are in `~/.local/state/claude-job`; finished ones are kept for at least 14 days after the end systemd reports, or without that after the time of the log file, which the job itself can change. A log is not rotated. A repository that is, contains or lies below that directory is refused, also for sessions.
- `agent-sweep` removes no build output and no worktree in the repository of a job or session that was running when the sweep began, including worktrees nested in it. A session that stays open in a main checkout therefore keeps the worktrees nested in it from being swept. A linked worktree outside the repository's directory is swept as usual, and so are repositories that a session can only read. If you rename the repository's directory while the job or session runs, `agent-sweep` no longer recognises it.
- `agent-sweep` sweeps nothing at all, and says so, when it cannot read the record of a running job or session, when a unit that is neither a job nor a session runs in `claude.slice`, when `XDG_RUNTIME_DIR` is not set or when the user manager's cgroup is missing. For the timer, that message is in the journal. A session started by a version without session records has none, so it stops every sweep until it ends.
- The hourly run of `agent-sweep` does not see processes outside jobs and sessions, such as an editor or a shell in a worktree. For those, only the idle rule and cargo's locks protect build output. A manual run sees them.
- The journal has starts and stops under `claude-host-exec`, and network errors under `claude-jail-net`.

## Launch variables

Set these in the shell that starts `claude`.

- `CLAUDE_PRESET`: `anthropic` (default) or `hetzner`, which runs the session on Hetzner Inference API models.
- `CLAUDE_GATEWAY`: `1` sends the `anthropic` preset through `claude-gateway`, which needs `claude-gateway login`; `0` does not, and unset follows `claude.gateway.default` (off by default).
- `CLAUDE_GPU`: `1` gives the jail the NVIDIA device nodes; the start fails when one is missing.
- `CLAUDE_SSH_AGENT`: `confirm`, `auto` or `off`; overrides `claude.jail.sshAgentMode`.
- `CLAUDE_SSH_FETCH`: `relay` or `prompt`; overrides `claude.jail.sshFetchMode`. A push approval of `/away` needs `relay`.
- `CLAUDE_HOST_EXEC`: `on` or `off`; overrides `claude.jail.hostExecMode`.
- `CLAUDE_PROMPT`: `terminal` or `dialog`; overrides `claude.jail.promptMode`.
- `CLAUDE_REVIEW`: `local` keeps the session's [review pages](#review-pages-on-another-machine) on this machine when `claude.review.enable` is on.

Child sessions follow the `CLAUDE_PRESET`, `CLAUDE_GATEWAY`, `CLAUDE_GPU`, `CLAUDE_SSH_AGENT` (`confirm` becomes `auto`), `CLAUDE_SSH_FETCH` and `CLAUDE_REVIEW` of the `claude-meta` launch; a launch entry that names a preset overrides `CLAUDE_PRESET` for that session.

## Hetzner preset

In the NixOS configuration:

```nix
imports = [ inputs.claude-nix.nixosModules.default ];
claude.enable = true;
```

In the Home Manager configuration:

```nix
imports = [ inputs.claude-nix.homeModules.profile ];
claude.enable = true;
claude.hetzner.keyFile = "/run/agenix/hetzner-token";
```

The file holds the Hetzner API token. Keep it under `/run`, or under `$HOME` outside every path the jail binds. A sops-nix path works too; your user must own the secret.
After switching, create the gateway key on the host and start a session:

```sh
claude-gateway key
CLAUDE_PRESET=hetzner claude
```

Restart `claude-gateway` when the token changes.

## Usage report, reset offer and statistics

All of this is off by default and concerns the accounts and calls of `claude-gateway`. [SECURITY.md](SECURITY.md#usage-report-and-statistics) lists what it opens to sessions.

### Setup

In the Home Manager configuration:

```nix
claude.gateway = {
  watch.enable = true;
  stats.enable = true;
  stats.push = {
    url = "https://usage.example.com";
    tokenFile = "/run/agenix/claude-usage-token";
  };
};
```

- `watch` and `stats` work without each other. `push` needs `stats.enable` and a [usage service](#usage-service).
- After switching, run `systemctl --user try-restart claude-gateway` and start new sessions. The timers run every 5 minutes, only while the gateway runs.
- The state is in `~/.local/state/claude-gateway-{usage,stats,report,limits}`. systemd creates these below the user manager's `XDG_STATE_HOME`, so leave that at its default.
- Every session can read the report in `claude-gateway-report`. With the profile, `/limits` in a session prints it without an approval.

### Reset offer

- It comes with `claude.gateway.watch.enable`. Once every Claude account is at 90 % or more of a limit and a usage reset would help, the terminals of the sessions show a notice, again every 5 minutes until you open the offer. After that it comes back when another limit reaches 90 % or the usable resets change. It stops by itself when the condition no longer holds.
- F6 in a session's tmux opens the choice on the host, with the best reset preselected. Up and Down choose, Enter uses the reset after a second without a key, Esc closes. A used reset cannot be taken back.
- The limits come from an undocumented endpoint. After an HTTP 429 the timer and F6 leave it alone for 30 minutes, so the report stays as it is and F6 offers nothing.

### Statistics

- Only calls through the gateway count.
- Days are in UTC, and sums are by account, model and project. A project is named after the session's directory under `~/.claude/projects`, which spells out its path, and a session can influence it.
- Sums are also kept per meta task, subagents included. A SessionStart hook of the profile records which task a session belongs to.
- `stats.txt` lists the tasks of this machine. A name is kept after the task's directory is gone.
- Costs are estimates at API prices. Cache writes count at the 1-hour price, so an estimate is rather too high, and tokens of unknown kind count at the input price. Claude models and those of the [Hetzner preset](#hetzner-preset) have prices. `?` means no known price; `>=` means a part has no known price and is not included.
- Hetzner's list prices in EUR (`lib/hetzner.nix`) count as dollars without conversion, and its cache writes cost the input price. Days from before this price list may have no Hetzner cost.
- The token file of `push` is read at every run and holds the token on one line.
- After you rename a machine in the service's `tokenHashes`, the other machines keep the copy under the old name and count those days twice. Remove `~/.local/state/claude-gateway-stats/rollup/peers/<old-name>` on each of them. If the old name stays in `tokenHashes`, the renamed machine also gets it back as another machine.
- A machine reinstalled in the middle of a day replaces that day's larger total on the service with what it has counted since.
- A machine keeps the days of at most 15 other machines. When it needs room, it removes one that the service no longer lists.

## Usage service

The service stores the daily sums, task sums, task names and account limits of several machines, gives each machine the others' daily sums and serves metrics for Prometheus.

### Setup

Make a token for each machine and print its hash, here for `laptop`:

```sh
(umask 077; nix run nixpkgs#openssl -- rand -hex 32 > laptop.token)
tr -d '\n' < laptop.token | sha256sum | cut -d' ' -f1
```

Store the token as the secret that `claude.gateway.stats.push.tokenFile` names on that machine, and delete `laptop.token`. The hash covers the token without its newline.

In the NixOS configuration of the server:

```nix
imports = [ inputs.claude-nix.nixosModules.usage-hub ];
services.claude-usage-hub = {
  enable = true;
  port = 8123;
  metricsPort = 8124;
  tokenHashes.laptop = "<hash>";
};
```

- The service speaks plain HTTP, on loopback unless `listenAddress` says otherwise. Put an HTTPS proxy in front of `port` that accepts request bodies of 1 MiB and does not redirect.
- `metricsAddress` and `metricsPort` are a second listener without a token, for Prometheus only. It serves `/metrics`.
- Per window, the metrics keep the 20 largest accounts of each machine, the 15 largest models, the 20 largest projects and the 30 largest tasks, and add up the rest as `(other)`. Models, projects and tasks are ranked over all machines.
- The metrics count the directories of all meta tasks as the one project `claude-task`.
- A calendar metric holds the tokens of each UTC day over 53 weeks, without cache reads.
- Machines and the service can be updated in either order. Task sums arrive once the service is updated.
- The service needs no backup for the sums: each machine uploads again the days of its own that are missing.

### Dashboard

This prints the path of the dashboard's JSON file, to import into Grafana:

```sh
nix build --no-link --print-out-paths github:j-brn/claude-nix#claude-usage-dashboard
```

It asks for the Prometheus data source through its `datasource` variable.

- A calendar cell's tooltip has the amount, and its date is the Monday of the cell's week. "Data does not have a time field" there means that the usage service is not reachable.

## Review pages on another machine

`/human-review` and the `design-review` helper show their pages at `http://<id>.localhost:<port>/?t=<token>` on this machine. A browser elsewhere reaches them through SSH or through a review relay.

### Over SSH

With the local URL, the helper also prints an `ssh -N -L <port>:127.0.0.1:<port> <host>` command.

- For a browser on another machine, run the command there and open the URL unchanged.
- `<host>` is this machine's hostname. Use the name under which you reach it.

### Review relay

A relay on your own server gives the pages an HTTPS URL that works in any browser after a sign-in. The review's container stays on this machine, which connects out to the relay. It is off by default. [SECURITY.md](SECURITY.md#review-relay) lists what it opens.

In the Home Manager configuration:

```nix
claude.review = {
  enable = true;
  url = "https://review.example.com";
  frameUrl = "https://review-frame.example.com";
  tokenFile = "/run/agenix/claude-review-token";
  localOnly = [ "/home/alice/Code/private" ];
};
```

- `claude.review.url` and `claude.review.frameUrl`: the https URLs of the relay's `publicHost` and `frameHost`, without a port, a path or a trailing slash.
- `claude.review.tokenFile`: the runtime path of this machine's token. Never use a path the jail can read.
- `claude.review.localOnly`: absolute paths of directories whose reviews never go through the relay. An entry names the root of a repository or a directory above it, and also covers the git worktrees of a repository there. An entry inside a repository has no effect. A design review is judged by the directory the helper runs in, not by its task directory. Name the real path, without symlinks, because the jail cannot resolve a symlink outside the project.
- `claude.net.reviewPort`: the loopback port where the user service `claude-review-tunnel` takes registrations from the helpers, 18701 by default. Set it in the NixOS configuration, which passes it on to Home Manager.
- The relay needs the NixOS module on this machine, whose egress rule protects that port.
- With the relay, the helper prints the URL `https://<publicHost>/<id>/?t=<token>` and no `ssh` command.
- A review gets the local URL instead when `localOnly` covers its directory, when the session was launched with `CLAUDE_REVIEW=local`, or when the relay does not answer. The helper says so for the first and the last. A review started under `localOnly` or `CLAUDE_REVIEW=local` stays local as long as its container runs. A design page that went through the relay before is replaced by a new local page at the next publish.
- The service reads the token only when it starts. If the file is missing at login, the service stays down until you start it.

### Relay server

Make a token for each machine and print its hash, here for `laptop`:

```sh
(umask 077; nix run nixpkgs#openssl -- rand -hex 32 > laptop.token)
tr -d '\n' < laptop.token | sha256sum | cut -d' ' -f1
```

Store the token as the secret that `claude.review.tokenFile` names on that machine, and delete `laptop.token`. The hash covers the token without its newline.

To rotate a token, make a new one the same way, replace the secret and the hash, switch both hosts and run `systemctl --user restart claude-review-tunnel` on the machine. To revoke one, remove its hash and switch the server.

In the NixOS configuration of the server:

```nix
imports = [ inputs.claude-nix.nixosModules.review-relay ];
services.claude-review-relay = {
  enable = true;
  publicHost = "review.example.com";
  frameHost = "review-frame.example.com";
  shellPort = 8123;
  framePort = 8124;
  tunnelPort = 8125;
  tokenHashes.laptop = "<hash>";
};
```

The three ports are plain HTTP on loopback. Put a reverse proxy in front of them that does the following:

- Serve both host names over TLS.
- Send `publicHost` to `shellPort`, behind a sign-in such as oauth2-proxy that returns to the full URL, query included.
- Send `/_tunnel/` of `publicHost` to `tunnelPort` without a sign-in, over HTTP/1.1 and with the `Connection` and `Upgrade` headers. Let these connections idle for more than 5 minutes.
- Send `frameHost` to `framePort` without a sign-in.
- Use long read timeouts and do not buffer responses.
- Accept request bodies of 4 MiB.
- Keep no access log for either host, since the URLs carry review tokens and frame labels.

[`pkgs/review-relay.nix`](pkgs/review-relay.nix) has an nginx configuration in its VM test, without the sign-in.

## Memory sync

claude-mem's observations and session summaries can be synced between machines through a self-hosted copy of claude-mem's sync hub.

### Setup

- The sync is off by default. The client is then built without it and everything stays local.
- Turning it off again needs no migration and keeps the local database.
- It needs the NixOS module, whose egress rule protects the proxy's port.

In the Home Manager configuration:

```nix
claude.memSync = {
  enable = true;
  hubUrl = "https://memory.example.com";
  tokenFile = "/run/agenix/claude-mem-sync-token";
  excludeProjects = [ "private-notes" ];
};
```

- `claude.memSync.hubUrl`: an https URL without a path.
- `claude.memSync.tokenFile`: the runtime path of this machine's token. Never use a path the jail can read.
- `claude.memSync.excludeProjects`: projects whose observations and summaries are not uploaded. A name also covers the project's git worktrees, `<name>/…`.
- `claude.net.memSyncPort`: the proxy's port, 18601 by default. Set it in the NixOS configuration, which passes it on to Home Manager.
- The user service `claude-mem-sync` listens on host loopback and adds the token, which no jail sees.
- User prompts are never synced.
- Session titles and project renames are synced, and `excludeProjects` does not filter them.
- When a project is added to `excludeProjects`, a batch already prepared for upload, at most 40 entries, still goes out. Its other entries are no longer uploaded by sessions started after the activation. Running sessions keep the old list, so end them first. Entries uploaded earlier stay on the hub and on the other machines.
- The service reads the token only when it starts. If the file is missing at login, the service stays down until you start it.
- After you create or replace the token, run `systemctl --user restart claude-mem-sync`.
- Without the service, sessions work as usual and entries stay queued.
- When the hub refuses the token, uploads pause. They are tried again about once an hour, at the next session start or when the status is read.

### Device id

- Activation writes a random device id to `CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID` in `~/.claude-mem/settings.json` when the id is missing or there is no database.
- After you restore a backup of the database or copy `~/.claude-mem` to another machine, empty this key and activate again before a session starts. Otherwise machines skip or collide with each other's entries.
- On NixOS, switching to an unchanged configuration does not activate again. With Home Manager's NixOS module, run `sudo systemctl restart home-manager-<user>.service` (the unit also runs at every boot). With a standalone installation, run `home-manager switch`.
- When `settings.json` is unusable (a symlink, invalid or empty JSON, over 16 MiB), activation only warns. Without a device id the sync stays off.

### Status

Run this in a session's shell. The host cannot, since each session runs its own worker in its own network namespace.

```sh
curl -s "http://127.0.0.1:$((37700 + UID % 100))/api/sync/status" | jq
```

- The state is that of this session's worker.
- `{"configured":false}`: built without sync, or no device id.
- `pending.observations` and `pending.summaries`: waiting for upload. They include entries of excluded projects, which stay there.
- `pending.prompts`: never reaches zero, ignore it.
- `quarantine`: entries taken out of the queue, with the latest reason.
- `health.state`: `ok`, `failing` or `auth_paused`, with the cause in `health.message`.
- `hub.reachable`: checked by the request itself.
- After a hub reset, a worker notices at its next pull, every 30 s in an active session and every 5 min when idle. After an hour without activity, a worker stops pulling and notices a reset only at the next session start. The worker queues its entries again and uploads them at the next new prompt or entry.
- Deletions, titles and renames sent before the reset are not sent again.

### Queueing entries again

- Quarantined entries are not uploaded. The hub or the client refused them.
- Entries that existed when claude-mem introduced its sync (database schema 47) are not uploaded either, since claude-mem marks them as sent.
- The SQL below queues both kinds again. It can run beside running sessions.
- The upload follows at the next prompt or new entry, or at the next session start.
- Uploading an entry twice does no harm.

- When a command prints "database is locked", it changed nothing and you can run it again.
- Do not type the writing statements into an interactive sqlite3 shell. It carries on after an error, even with `-bail`, so the `DELETE` can run although the `UPDATE` failed, and the entries are then lost to the queue.

Type the two read-only queries into this shell:

```sh
nix shell nixpkgs#sqlite --command sqlite3 -readonly ~/.claude-mem/claude-mem.db
```

Count them:

```sql
SELECT 'quarantined' AS state,
  (SELECT count(*) FROM observations WHERE synced_at = -1) AS observations,
  (SELECT count(*) FROM session_summaries WHERE synced_at = -1) AS summaries
UNION ALL SELECT 'launch-excluded',
  (SELECT count(*) FROM observations WHERE synced_at > 0 AND origin_device_id IS NULL
    AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'observation')),
  (SELECT count(*) FROM session_summaries WHERE synced_at > 0 AND origin_device_id IS NULL
    AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'summary'));
```

Show the quarantine reasons:

```sql
SELECT kind, count(*) AS entries, iif(kind <> 'mutation' AND raw_body ->> '$.deleted', 'deletion: ', '') || reason AS reason
FROM sync_dead_letter GROUP BY 1, 3;
```

Queue the older entries, counted as `launch-excluded`:

```sh
nix shell nixpkgs#sqlite --command sqlite3 -bail -cmd '.timeout 10000' ~/.claude-mem/claude-mem.db <<'SQL'
BEGIN IMMEDIATE;
UPDATE observations SET synced_at = NULL WHERE synced_at > 0 AND origin_device_id IS NULL
  AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'observation');
UPDATE session_summaries SET synced_at = NULL WHERE synced_at > 0 AND origin_device_id IS NULL
  AND id IN (SELECT origin_local_id FROM sync_launch_exclusions WHERE kind = 'summary');
DELETE FROM sync_launch_exclusions WHERE kind IN ('observation', 'summary');
COMMIT;
SQL
```

Queue the quarantined entries:

```sh
nix shell nixpkgs#sqlite --command sqlite3 -bail -cmd '.timeout 10000' ~/.claude-mem/claude-mem.db <<'SQL'
BEGIN IMMEDIATE;
UPDATE observations SET synced_at = NULL WHERE synced_at = -1;
UPDATE session_summaries SET synced_at = NULL WHERE synced_at = -1;
DELETE FROM sync_dead_letter WHERE kind IN ('observation', 'summary') AND raw_body ->> '$.deleted' IS NOT 1;
COMMIT;
SQL
```

- This does not cure the reason for a quarantine. An entry is quarantined again when its content is invalid, or when the hub already holds its revision with other content, as after restoring an old database without a new device id.
- Refused deletions, titles and renames are not sent again, so the quarantine count need not reach zero.

### Hub

- `packages.x86_64-linux.claude-mem-sync-hub` is the hub, built from the same claude-mem source as the client.
- Another flake can build it from the source tree with its own nixpkgs: `pkgs.callPackage "${claude-nix}/pkgs/claude-mem-sync-hub" { }`.

| Variable | Value |
| --- | --- |
| `DATABASE_URL` | Postgres URL without a password. TLS is required and the certificate must match its host. |
| `PGPASSWORD` | Postgres password. |
| `DATABASE_CA_FILE` | CA that signed the Postgres certificate. |
| `HOST` | `127.0.0.1` or `0.0.0.0`. |
| `PORT` | Port to listen on. |
| `SYNC_TOKEN_SHA256` | Lowercase hex SHA-256 hashes of the machines' tokens, separated by spaces or commas. |
| `CMEM_INTERNAL_PROJECTOR_SECRET` | At least 32 printable ASCII characters without spaces. |
| `AUTH_CACHE_TTL_SECONDS` | Optional, 60 to 3600, default 900: how long the hub caches a token it has accepted. |

- `SYNC_TOKEN_SHA256` hashes each token without its trailing newline, which the proxy strips. `tr -d '\n' < <token-file> | sha256sum` prints the hash.
- `claude-mem-sync-hub reset`, run beside the hub with `PORT` and `CMEM_INTERNAL_PROJECTOR_SECRET`, starts the log over. Every machine then uploads its entries again.
- The ingress must forward only `/v1/sync/ops`, `/v1/sync/changes` and `/v1/sync/status`. `/health`, which queries the database without authentication, and `/internal/v1/*` are on the same port.
- The proxy sends the hub's `host:port` as `Host`.

### Live test

On the host, this syncs a few entries both ways through the real hub with temporary databases:

```sh
nix run .#claude-mem-sync-test -- live <hub-url> <token-file>
```

- Do not run it on two machines at once.
- It prints what stays on the hub: two fixed test devices, six deletion records, and 12 log operations per run that contain the text of the test entries.
- Each syncing machine gets two empty sessions.
- It uses `/tmp/claude-mem-sync-test` and the ports 18611 and 18612. Any local process can use the token through these ports while it runs.
- Its workers run in a bubblewrap sandbox without access to your home directory or the token.
- When the run is killed hard, its processes end with it, but `/tmp/claude-mem-sync-test` stays. Remove it before the next run.

## Layout

- `modules/`: the Home Manager and NixOS modules.
- `profile/`: instructions, agents, skills, hooks, settings and model routing.
- `pkgs/`: the package derivations.
- `lib/`: network defaults and the Hetzner model list.
- `tools/`: the Rust tools, shell scripts and tmux configurations.

## Development

```sh
nix develop
nix flake check
```

In the dev shell, `cargo` is the [crane-cargo](https://github.com/j-brn/crane-cargo) wrapper. `build`, `test`, `run`, `clippy` and its other supported commands go through Nix and refuse untracked files that the build may read; `--add-untracked`, placed directly after the command, registers them with `git add -N`. Calls the wrapper does not support run the real cargo. Pass `--release` to reuse the builds of `nix flake check`.
