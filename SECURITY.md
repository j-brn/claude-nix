# Security limits

The jail narrows what a session can write. It does not control everything a host tool later does with those writes.

## Network and SSH

- With the git relay on (the default), any process in the jail can read and send out every repository your SSH agent's keys can read on a listed host. There is no prompt and no owner allowlist, only a journal line under `claude-ssh-agent`.
- The relayed ssh runs on the host, so it reaches listed hosts the jail cannot, such as hosts on a VPN or the LAN.
- Stopping `claude-egress` deletes its nft table, which removes all egress filtering from running jails, including the block on private addresses.
- In `auto` SSH agent mode, git signatures pass without a prompt. A 30-minute approval in `confirm` mode does the same for that key in that session.
- An approved login as another user is a full shell. Nothing sees or limits what runs there, and connection sharing lets one approval carry several sessions.
- The filter refuses every request on a connection that OpenSSH marks as forwarded, and git signatures that `ssh` itself asks for, so agent forwarding from the jail does not work. A socket passed on with `ssh -R` still lists keys and raises login prompts. Another client, or `ssh -A` in a `docker build --ssh` step, is not caught and can still get signatures.
- The check that a login as another user comes from `ssh` only keeps containers out, because a session can forge the process name.
- Any jail without a push approval can trigger `claude.jail.sshAgentUnlock` by listing keys while the agent holds none. The F7 popup and a window of the program name no jail; the unlock screen of `claude.jail.unlockPhraseFile` does. In `auto` mode, unlocking then lets that jail sign without a prompt.
- A jail can draw the same screen. Only your phrase tells them apart, and only when you look for it. A Deny on the real one silences that session, but a jail that disconnects early can take its screen away before you can choose Deny, since Enter counts there only after a second without a key. If the Deny cannot be written, as on a full runtime directory, only the SSH agent filter or host command broker that showed the screen knows of it, so the other can ask again.
- The phrase is spent once a jail has seen it: change it then. An approved `host-run` command can read the file.
- The launcher checks that a jail cannot read the phrase file only when a session or a job starts. A session that already runs in the directory where you then write the file can read it. The check also misses a second path to the same file, such as the source of a bind mount like `/persist`.
- Type the password only on an unlock screen that shows your phrase, or in a popup you opened with F7, and only once it is visible. Keys typed ahead, such as over a slow SSH link, can reach the pane: keys that arrive together with F7 go to whatever shows when the popup closes. Press F7 again for every new try. A jail sees keys appear in the agent, and with focus reporting also sees the popup open and close, so it can then draw a fake "wrong password" popup.
- The notice `Keys locked: press F7, then type in the popup` can be forged. Any jail can raise it on all sessions, and it names none. It can stay for the whole `claude.jail.promptTimeout` although the command that caused it is gone.
- When a listing is still waiting at the end of that timeout, the session's SSH agent filter starts no unlock program and shows no unlock screen, and so raises no notice, until keys were seen again; F7 still works. When every caller left before the end, the next listing after it starts the program again, once per timeout, or shows the screen again, so a jail that lists and disconnects can raise the notice or the screen over and over. From the second screen in a row that lost all its callers, and after one that closed while the unlock program still ran, the next screen waits at least 30 s, or a quarter of `claude.jail.promptTimeout` if that is less.
- Close the popup with Esc and read what is below it before the next key, since keys typed after it has closed go there. A host prompt there waits for a new quiet second when tmux reports that the popup closed. tmux sends no such report while a second terminal shows the same session, and none into a child's view. A prompt below an open popup can expire. If the popup's program cannot start, your keys go to the pane.
- The password passes through the configured program. From the unlock screen it also passes through tmux, the prompt program and a pipe to that program. The asterisks show its length.
- Keys typed after the unlock screen has closed reach what shows next. A Deny at the choice closes it at once. Otherwise it closes by itself only after a time without a key: a second after an unlock, an Esc in the password field or a request that ends while the unlock program runs, 3 s when the request ended at the choice, a minute when it ended in the password field. In that last one-second case it shows `Unlocking…`, the program goes on with the password you entered and Esc does not close the screen. Esc closes either `This request has ended` notice at once.
- A kill of the whole prompt program while you type the password is not covered: the rest of the keys reach what tmux shows next.
- An approved `host-run` command gets `CLAUDE_UNLOCK_UNTIL` and can send notices to the private tmux servers. With the unlock screen it also gets `CLAUDE_UNLOCK_PIPE`, so it can raise the screen with the text you approved, and it can record an unlock that never happened, which ends the silence of every session after a Deny.
- Fetches sent over HTTPS by `claude.jail.httpsFetch` rest on the web PKI instead of the pinned host key, and you no longer see them.
- The `httpsFetch` rules match names by case, so an exception spelled differently from the remote URL is fetched over HTTPS.
- Containers can reach greetd's socket under `/run`, and `/run/systemd/resolve.hook/` stays visible to them.
- The masks that hide host sockets and secrets from `claude-docker` lapse when a service recreates its directory, until `claude-docker` restarts. The docker, GitLab, claude-mem sync, review tunnel and IDE MCP filter services mask the system-wide agenix, `/run/keys` and sops-nix directories, the core dumps and the journal; `claude-gateway` sees almost nothing below `/run`. The IDE MCP filter also masks `$XDG_RUNTIME_DIR`, where Home Manager's sops-nix and agenix modules put their secrets by default.
- The masks of the core dumps and the journal name the usual paths only. The same files under a second path, such as the source of an impermanence bind mount or a mounted snapshot, stay readable to sessions.

## Loopback ports

- The egress filter refuses new connections to the gateway, GitLab MCP, claude-mem sync, review tunnel and IDE ports when the listener runs in a top-level cgroup other than `user.slice`. Any process of any logged-in user can still stand in while the real service is down.
- Jail-written code that a host tool runs, and approved `host-run` commands, can listen on those ports with your rights.
- A container or build can hold one of those ports so the real service cannot start.
- Your programs and the `/ide` relay can reach any other loopback port a container or build takes, including ports named by IDE lock files.
- The listener rule is absent for running jails while `claude-egress` is stopped, or after a failed first reload. It misses listeners in the root cgroup, and another table's `notrack` rule bypasses it.
- Any jail can name any project that is open in the IDE under `claude.projectsDir`.
- The IDE filter checks a path before the IDE opens it, so the target can change in between.
- The `ssh -L` command of a review page opens its port on the other machine's loopback too, where only the token in the URL keeps other users out.
- That command is output of a session, so read it before you run it on the other machine.

## GitLab MCP

- Every jail can read everything the token can read, without a prompt. Use a token with only `read_api`, preferably for one project or group.
- Issue, merge request and job content is untrusted and may carry secrets. A session steered by it can read all the token covers and send it out.
- Only an nft rule protects the port, because the bearer is public in the Nix store. The rule is missing when `claude-egress` is stopped, its ruleset failed to load or the home module is used without the NixOS module, and then any local process can read GitLab.
- The rule admits the jail group, not one user, so on a shared host every jail user reaches the same server.
- The GitLab service is not egress-confined.

## Memory sync

- Every session can read all synced memories, and while it runs it can plant or remap memories for all machines. Planted memories are loaded into later sessions on every machine.
- A running session can also overwrite and delete the synced copies of other machines' memories on all machines, since the hub does not tie a device id to a token. A machine's own database keeps its own entries.
- A running session can register made-up devices until the hub's limit of 64 is reached. The hub then refuses new machines until a reset.
- The hub and its backups hold observations and summaries in plain text.
- Only an nft rule protects the port, because the bearer the jail uses is public in the Nix store. The rule is missing when `claude-egress` is stopped, its ruleset failed to load or the home module is used without the NixOS module, and then any local process can read and write the synced memories.
- The rule admits the jail group, not one user, so on a shared host every jail user reaches the proxy.
- Another logged-in user can bind the port while the proxy is down, for example while the token file is missing. That process then receives the observations and summaries not yet uploaded and can answer with planted ones.
- The sync proxy is not egress-confined.
- The hub's health and internal endpoints share its listener, so the ingress must forward only the three sync paths.
- `excludeProjects` does not filter session titles and project renames.

## Review relay

With `claude.review.enable`, review pages are published through the relay. The sign-in at its reverse proxy and the review's token protect a review. The relay passes on only responses that carry the review's `Review-Id`, the tunnel connects only to ports of the docker range, and the relay holds hashes of the machine tokens, not the tokens.

- All relayed reviews share one origin, separated only by path. A hostile session controls its container, so it can script that origin, reach other reviews open in the same browser and set cookies for the parent domain.
- A hostile session can publish sandboxed pages on the frame host.
- The relay's host sees everything that passes and can forge it, verdicts included.
- A stolen machine token allows the same as a hostile session until its hash is removed.
- A frame URL needs no sign-in, only the label.
- difit keeps comments with code snapshots in the `localStorage` of the shared origin, where they outlast the review.
- On the first sign-in the review token passes through the identity provider's redirect state.
- `claude.review.localOnly` and `CLAUDE_REVIEW=local` guard against accidents, not against a hostile session.
- `claude.review.localOnly` compares paths. An entry inside a repository has no effect, and neither has one that goes through a symlink the jail cannot resolve. A linked worktree of a repository with a separate git directory is judged by its own path and that directory, not by the main worktree. A design review is judged by the directory the helper runs in, not by its content. Where git cannot read a repository that has a `.git`, any entry keeps the review local.
- A hostile session can block the relayed reviews of other sessions on its machine, by taking all 16 reviews or keeping the tunnel's control API busy. Those reviews then fall back to the local URL. Other machines are not affected.
- When a deregistration is lost, the review stays published until its port refuses connections or for 24 hours after the last request. An open design page keeps sending requests. The same happens when a design review page ends by itself, after 24 hours without a publish or a verdict, in a crash or with a restart of the docker daemon, and its task runs no `design-review` command afterwards. Until the registration ends, docker can give the port to another container, which then receives the review's requests, token included. The relay drops responses without the review's `Review-Id`.
- Only an nft rule protects port 18701 (`claude.net.reviewPort`) from other local users, because the bearer the jail uses is public in the Nix store. The rule is missing when `claude-egress` is stopped, its ruleset failed to load or the home module is used without the NixOS module, and then any local process can register a port of the docker range.
- While `claude-review-tunnel` does not run, another local process can listen on that port.
- The tunnel service is not egress-confined.
- After the relay restarts, and until the owner has dialled in again, another machine with a valid token that knows a review's id could register it.

## Git

- Host `git status`, `diff` or `commit` in a repository the jail wrote to can still run jail code, through nested repositories or submodules.
- A read-only mount in a running jail is lost when a host program replaces the mounted file, as host `git config`, `git remote add` and `git push -u` do with `.git/config`. That jail can then write the file until it is restarted.
- `.git/modules`, and worktrees, nested repositories and submodules created during a session, are not guarded.
- A `core.hooksPath` or `include.path` that points into a jail-writable path is not guarded.
- When `~/.config/git` is a symlink to a directory a jail can write, such as one in a dotfiles repository you start a session in or in `claude.jail.extraBindPaths`, that session can change the configuration host git uses, although the jail's mount at `~/.config/git` is read-only. A session that can write `~/.config` or that repository can also point `~/.config/git` elsewhere, and the next jail then gets that target read-only. A launch is refused for such a symlink only when `~/.config/git` itself lies in the session root.
- A session started in `~/.config` can write the other host configuration there, and when `~/.config/git` does not exist it can create it and so choose the configuration that host git uses. No launch check refuses that.
- Repositories below a launch directory that is not itself a repository are not guarded.
- A signed local commit is not necessarily reviewed: sessions review a range before a push, an integration or a hand-over, and a run that ends early leaves unreviewed commits on the branch.
- A `.git` that a child session's output directory holds at launch is guarded, but its content is the child's.
- `safe.bareRepository` covers only git that reads `/etc/gitconfig`. A user setting overrides it, and libgit2 and gitoxide are untested.
- A session can plant a guarded file that makes later launches in that repository fail until you remove it.

## Persistence and host tools

- The jail can write a repository's `.claude/settings*.json` and `.mcp.json`, including the keys that approve MCP servers.
- It can write `~/.claude-mem`, plugin data and other sessions' project memory, and all jails share `~/.cache/claude-jail`.
- `~/.claude/handoffs` is shared and writable, so one session can leave a handoff that the next session in another repository follows.
- A hard link or symlink that already exists in a read-only directory stays as it is.
- A host program other than activation that replaces `~/.claude/settings.json` or `CLAUDE.md`, or Home Manager removing a directory whose last entry was dropped, removes the mount. So does activation, with a warning, when the file has a second hard link. Keys a jail added to `settings.json` survive activations.
- `~/.claude.json` can change between the launcher's MCP server check and Claude Code reading it.
- Host tools run jail-written content with your rights, for example direnv's cached files and cargo or rust-analyzer build scripts.
- `claude`, `claude-meta`, `claude-attach` and the launchers they start still load what an `LD_*` variable of your shell names, because the dynamic linker reads the variable before their first instruction runs. Do not start them from a shell where such a variable names a directory a jail can write. Once running, the launchers, the host command broker and the SSH agent filter remove these variables from their own environment or rename them, so the tmux servers, the F9 shell and the other host programs they start get no `LD_*` variable.
- An `LD_*` variable listed in `claude.jail.passEnv` keeps its value in a session's jail. It is already in effect in the jail's first program, so what it names is loaded before that program checks the mounts and replaces the host's `/dev/pts`.
- `crane-cargo` and its `cargo` wrapper reuse plans and bases recorded in `crane-cargo/records/` in the cache directory (`$XDG_CACHE_HOME`, else `~/.cache`). Jails share them when `XDG_CACHE_HOME` is unset or names a directory several jails bind. When it is unset, the host's `cargo` does not read them. A session can plant a plan that makes another jail's `cargo run` start its program, or `cargo test` report a false pass. The host's records are exposed if that variable names a host directory the jail binds writable at the same path. `cargo run --evaluate --base none` ignores recorded plans and bases. Sessions can write most of the git directory and so influence host calls in other ways.
- `agent-sweep` runs git in every repository below its directory, and git runs the filters a repository configures. They cannot write below that directory. The timer's service also closes off the network and the rest of the home directory. A manual run does not: a planted filter can then read your whole home directory, write to it outside the swept directory and use the network. The timer's service can read the job records, the job logs and the session records, but the git filters of a repository cannot.
- A session can keep `agent-sweep` from working, for example with a git filter that leaves processes behind or fills shared memory. That costs disk space, not data.
- `agent-sweep` leaves the repository of a `jail-job` or a session alone that was running when the sweep began. It reads from the cgroup of the job's or session's unit whether it runs. This covers every process of the job or session, because its command is process 1 of its PID namespace, so none of its other processes outlives it. The repository comes from the record the host wrote. For a session, the launcher writes that record to `$XDG_RUNTIME_DIR/claude-session`, which no jail can reach, and does not start the session without it. `agent-sweep` sweeps nothing, and says so, when it cannot read the record of a running job or session, when a unit that is neither a job nor a session runs in `claude.slice`, when `XDG_RUNTIME_DIR` is not set or when the user manager's cgroup is missing.
- For a job or session that starts during a sweep, and for a repository that a session can only read, only the idle rule and cargo's locks protect build output. The same holds in the timer's service for processes outside jobs and sessions, such as an editor or a shell in a worktree. A manual run sees those.
- A hostile jail can start a process in the cgroup of a job or session whose unit is still loaded, so that its repository still counts as busy after it has ended. That costs disk space, not data.
- The jail reaches the Nix daemon as your user. When `nix.settings.trusted-users` names your user or one of its groups, for example `@wheel`, a session can make the daemon run a script as root, outside the jail.
- `CLAUDE_GPU=1` exposes the NVIDIA kernel driver to the jail. It keeps CUDA's compiled kernels in the cache all jails share, so one jail can change what another runs on the GPU.
- A session start runs Graphify over the repository's content inside the jail. The graph in `graphify-out/` comes from that content, so it is untrusted data. A repository can commit its own graph, which the hook leaves alone and only the instructions tell agents not to use.

## Guard hooks

- The SSH reason and subagent Bash guards are guardrails only. Scripts, `bash -c`, aliases, full paths, most wrappers, a heredoc fed to `bash`, `"$(ssh …)"` and unusual quoting get past them.
- The guard that denies `git stash`, `git gc`, `git prune` and `git worktree prune` in child sessions catches common forms only. Git can still start its own automatic gc.
- The guards match only listed commands, so `git rebase`, `git cherry-pick`, `git revert`, `git tag -s` and `nix copy --to ssh://` pass. Guards on edits do not see writes made through Bash.
- Read-only agents such as `scout` have `Bash`. The Bash guard stops common commits, pushes and deploys, but only their instructions keep them from writing files.

## Host prompts

- An approved `host-run` command runs with your full rights and can tamper with later prompts.
- The host command broker drops variables such as `KUBECONFIG` that name jail-writable paths, which in a discovery task include the whole projects directory. An approved command can then hit its default target.
- An approved `host-run` command gets no `LD_*` variable of the launching shell. A command that needs one has to set it itself, as in `LD_LIBRARY_PATH=… command`, which the prompt then shows.
- The `claude.jail.sshAgentUnlock` program gets a cleared environment, because the `PATH` or `BASH_ENV` of the launching shell can point into a directory a jail can write. It gets `HOME`, `USER`, `LANG`, `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME` and `GNUPGHOME`, plus `TERM` on F7, or `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `DBUS_SESSION_BUS_ADDRESS` and `CLAUDE_UNLOCK_UNTIL` from the SSH agent filter. For the unlock screen, and for the filter's try before it, it gets only the first eight of these and `CLAUDE_UNLOCK_STDIN`.
- Terminals that reorder right-to-left text can show a command differently from what runs. Deny it if unsure.
- The reason an SSH, `host-run` or `jail-job` prompt shows is written by the session and is not checked.
- Rows of a `host-run` or `jail-job` prompt that start with `»` are quoted text, such as the command, directory and reason.
- A terminal prompt that fits starts with Allow selected, so Enter approves it once no key has arrived for a second. In a taller one Allow can be chosen only once the last row is on screen, and is then already selected, so an Enter meant to go on approves after a quiet second. Reaching the last row means the text was sent to the terminal, not that it was shown or read: with fast paging on a slow link, tmux can drop the pages in between. A prompt also takes over the terminal while you type in the F9 shell, so look at the screen before Enter.
- The session's screen that a prompt can show is the one from when the prompt appeared.
- A zenity dialog stays on screen after its request was cancelled, until you answer it or it times out. An approval of pushes or host commands answered then approves nothing, but `30 min` on a signature dialog still allows that key.
- A terminal that attaches to a `claude-meta` session, sends Enter and disconnects within some tens of milliseconds can still answer a prompt open in a child's view (F12).

## Away runs

- The host cannot tell a force push from a fast-forward, so any process in a jail that a push approval covers can rewrite the approved branch. The journal under `claude-ssh-agent` records the old and new commit of each approved push. Protect the branch on the server.
- A push approval is for the whole task, not for one child session: every child of the task can use it. Only instructions decide which commits go out.
- A command approved ahead is matched by its exact text and directory, not by what it reads. Scripts, configuration and other files it reads can change after you approve.
- A switch or deploy approved ahead activates as root what its branch holds when it runs, including what the sessions pushed after you approved, and you have not read it. The switch command that `/away` writes limits how many commits and which files may differ, not what they hold or what a changed `flake.lock` points to, and only instructions make the session use that command.
- The command prompt adds `Builds and activates as root whatever that branch holds then, …` only when a command contains `nixos-rebuild` or `--sudo`. Quoting inside the command can avoid that, and other deploy tools do not add it, so a missing line proves nothing.
- `/back` asks for the revoke from inside the jail, so a session can leave it out or delay it. The host enforces only the deadline, after which it approves no further push or command and cuts off a running push. The refusal of other logins, `host-run` commands and jobs lasts past it, until the revoke or a normal end of the session.
- When the SSH agent filter of the session that asked for a push approval is killed, for example by the OOM killer, the approval stays on the host. Child sessions of the task that still run can push to the listed branches until the deadline, and their other logins stay refused until the next start of the meta session.
- A revoke cuts off a running push too. Neither a revoke nor the deadline stops a command that has started.
- An unlock dialog of `claude.jail.sshAgentUnlock` that was already open when you gave the push approval, from a program run without the unlock screen, can stay up until its timeout.
- A server may still apply a push whose pack was sent in full before the revoke or the deadline.
- Under an approval, the refusal of everything it does not list starts only once it is stored. A login, `host-run` or `jail-job start` in the instant after your yes can still open an ordinary prompt. Git signatures in `confirm` mode prompt as before.

## Sessions and the host shell

- A session outlives its terminals and keeps its SSH agent filter, host command broker and network until Claude exits.
- The F9 shell has your rights and starts in a directory the jail can write, or in your home directory when that one was moved or replaced by a symlink. Your shell configuration runs there before you type anything. A prompt such as starship runs `git status`, which runs a filter command from a `.git` that the jail made in the subdirectory the session was launched in. direnv, once you allowed the `.envrc`, loads files under `.direnv` that the jail can write. That code has your rights, and so root where `sudo` asks for no password.
- The shell and what runs in it end when Claude exits, which the jail can cause at any time, so run nothing there that must not be interrupted.
- Text you copy from Claude's pane into the shell runs with your rights.
- While no shell is open, Claude's pane has no label, so Claude can draw a shell and its label too. Trust a shell only after you pressed F9 and see both labels.
- The jail's tmux has `escape-time 0`, so on a slow link a function key that arrives in parts can be typed as text into the active pane, also the host shell. An outer tmux of yours with `escape-time 0` can cause the same.

## Image paste

- Every session's jail can read an image that Ctrl+V or `claude-paste-image` stored, until the first new image or session launch after 24 hours. That includes an image, or part of one, that was read but not pasted because the 0.7 s ran out.
- Whatever makes the terminal send Ctrl+V to Claude's pane triggers the read of the clipboard's image.
- A child's view keeps the environment of the terminal that attached last, also after that terminal left and when the view is opened again, until another terminal attaches. With a local and an SSH terminal on the same meta session, Ctrl+V over SSH can so read the clipboard of the local machine.
- `claude-paste-image send <host>` trusts that host with the image.
- tmux holds the keys typed after Ctrl+V for up to about 0.7 s and then gives them to whatever the terminal shows. The limit is below the quiet second of a host prompt, so a held Enter does not approve one.

## Jobs

- A `jail-job` job keeps the repository, the jail's cache, the extra paths, the network, docker and the GPU until it ends, also after its session has ended.
- The approval covers the command string, not the files it runs, which can change before and after you approve it.
- Every session rooted in the same directory as the job (a worktree counts separately) that has `jail-job` can read its log and stop it without a prompt. The log is untrusted.
- When systemd does not report a job's end, the 14 days it is kept count from the time of its log file, which the job can change.
- Containers a job starts survive `jail-job stop`.
- A job reaches the forwarded MCP ports, so it can read all the GitLab token covers. It can also read and write the synced memories.
- Stopping `claude-egress` removes the egress filter from running jobs too.
- A job can make a `.git` in a repository root that has none, also after its session has ended, as a session can.

## Cross-repository tasks

- A discovery task's meta orchestrator can read the whole projects directory, untracked files included, and has internet access.
- Child sessions of a task make git signatures without a prompt, even when `claude.jail.sshAgentMode` says `confirm`. Only `off` holds for them.
- A child session writes the `view` file that says whether an agent's transcript is open, and controls the screen on which the launcher looks for the agents screen. It can so get a nudge refused, or `continue` typed into another view of itself.
- A launch records only the path of the brief, so the brief can still change after you approve it.
- A confirmed member repository gets folder trust, and all later child sessions of the task can read it.
- The rules for child sessions on pushes and on work on a remote host are instructions, not hooks. Only the SSH login prompt enforces anything, or under a push approval the git relay, which checks a push's host, path, branch and count and refuses other logins. The question about a push shows the remote's name, not its URL.
- Child sessions of one repository, also of different tasks, can all write the whole repository and its `.git`, so each can change the branches, worktrees and files of the others. Only instructions and one [guard hook](#guard-hooks) keep them apart.
- A child of one task can plant code in the worktree of another task. The other child may then run it, commit it and sign it, and so expose the repositories that only the other task can read.
- A jail gets the guards on a worktree's `commondir` and `config.worktree` when it starts. A jail already running when the worktree is made never gets them and can write both files until it ends.
- The launch prompt names the other tasks that run in the repository when it opens, not one that starts while it is open.
- Any child of the repository can move a task branch. Only the rules tell the child to push exactly the SHA that was allowed; nothing enforces it.
- A rebase before a push rewrites reviewed commits, and only instructions make sure the result is reviewed.
- The fast-forward after a push changes files in your checkout.
- Sessions of one repository share Claude Code's per-directory state and memory.
- A `.git` or bare repository the meta orchestrator creates in the task directory can run code in an approved host command there.
- Task status, the panel, `--list` and `claude-attach` show what jails wrote, so they can be wrong. `--clear` trusts it to decide which tasks are finished.
- The meta orchestrator runs a deploy, a switch of this machine or a procedure on a remote host when you give it that run. Its rules for this are instructions, not hooks. The host prompt shows the command, not what it does to the target, and the effects you approve in the session reach you as the session reports them.
- A deploy tool that an approved host command runs executes the pushed repository's code with your rights. It runs from a fresh clone outside every jail, so ignored files a child session left in a working tree do not reach it, but whatever was pushed does.

## Model routing

- With `claude.gateway.default` on, every session without `CLAUDE_GATEWAY=0` gets the gateway's key file and shares the gateway's accounts.
- The gateway does not keep providers apart. Any session with its key can use every signed-in account by model name, so a Hetzner session can reach Anthropic, and the reverse. Codex is also reachable through routes that take no model name, which send the session's data to that provider.
- Claude model names go only to Claude accounts, with two exceptions: `claude-fable-5-dd-<reversed id>` is decoded to the model it encodes, and Codex's realtime route accepts any name that contains `realtime-preview`.
- `claude-gateway reset` and `offer` run on the host only, but every jail, also of a gateway or Hetzner session, can read the org login's token in `~/.claude/.credentials.json` and could call the same endpoint. The usage and reset endpoints are undocumented and can change.
- `claude-gateway login` runs the provider tool on the host, outside the gateway's sandbox, in a private directory that the gateway does not see.
- Of what the tool writes there, only the new account file goes into the gateway's directory.
- `login` prints the tool's output without filtering control characters.
- With the NixOS module, a compromised gateway cannot take the callback port of a login, 54545 for `claude` and 51121 for `antigravity`, on IPv4 or IPv6, and cannot connect to it. `net-confine` allows it neither, and the module reserves both ports, so a `listen` without a bind does not get them. A host that reserves ports of its own must set `net.ipv4.ip_local_reserved_ports` to one value with `lib.mkForce` that keeps 51121 and 54545, or this protection is gone.
- Without that reservation it can take the port with a `listen` without a bind. A Claude login uses PKCE, so a gateway that takes the port cannot redeem the code. The `antigravity` login has no such verifier. A compromised gateway that catches its redirect, also on the IPv6 loopback where the login does not listen, gets that Google account's tokens, and you see only a failed login. After a failed `antigravity` login, revoke the app's access in the Google account. The other providers use device flows without a callback.
- A compromised gateway can delete, replace or add account files, and can make `login` and `key` fail.
- Under the Hetzner preset a small model judges auto mode permissions, through an undocumented variable that an update may drop.
- A session started without the jail launcher gets no preset variables, so no pinned models or routes.

## Usage report and statistics

- With `claude.gateway.watch.enable` or `claude.gateway.stats.enable` on, every session can read `~/.local/state/claude-gateway-report`.
- `limits.txt` there, from `watch`, holds the accounts' emails, organization names, limits and reset grant ids.
- `stats.txt` there, from `stats`, holds emails, model, project and task names, task ids, token sums and estimated costs. Where two accounts share an email it also holds the organization, and for an account without a unique label the name of its account file.
- With `claude.gateway.stats.push`, `stats.txt` also covers the other machines and names them.
- Reading the reports calls no provider. A jail cannot open or confirm the reset offer.
- A jail with the gateway's key can use up the accounts' quota and so bring about the offer. Using a reset still takes your choice.
- A project name spells out the path of the directory the session started in, cut to 60 characters.
- With `claude.gateway.stats.push`, the service gets for each day the account labels (usually the email), models, project names, token counts, call counts and estimated costs, and the task ids and sums per task. It also gets the ids and names of all named tasks of the machine, up to 1000, including removed tasks and tasks without counted calls. With `watch` on too, it also gets the account labels with their limit names, percentages and reset times.
- A jail chooses project names, since it can create directories under `~/.claude/projects`.
- A session can send another session's id with its calls and so book its tokens on that session's project and task.
- A jail that writes `~/.claude/task-sessions` chooses the task a session counts for.
- It can also use a task id of its own choice, up to 32 characters of `[a-z0-9-]`. The id then shows in `stats.txt` and, with `push`, at the service and possibly in the metrics.
- It can remove or spoil the records of other sessions.
- The statistics unit sees `~/.claude/task-sessions` and all of `~/.local/state/claude-task` read-only, so the plans, briefs, reports and handoffs of every task are in the view of a unit that holds the push token. The program reads only names in the first and only the top-level symlinks in the second.
- The launcher sockets `<task>.sock` also lie in `~/.local/state/claude-task`. The statistics unit may not open unix sockets, so it cannot talk to a launcher.
- The gateway cannot see the report directory. It writes `~/.local/state/claude-gateway` and `claude-gateway-usage`, so a compromised gateway can fake the usage data.
- The names and numbers in the reports come from files the gateway writes, so a compromised one can still pass text to every session, account tokens included.
- Below `/run`, the gateway and the watch unit see only `/run/systemd/resolve`, the gateway also its Hetzner key file and the watch unit also the tmux socket directories.
- The push token and the review relay's token (`claude.review.tokenFile`) are also masked by path. A token file outside `/run` that is created or replaced while the gateway runs may become readable to it.
- The gateway keeps the Hetzner key it saw when it started. After changing the key, run `systemctl --user try-restart claude-gateway`.
- If `/etc/resolv.conf` links to another directory below `/run`, such as `/run/NetworkManager`, the gateway and the watch unit cannot resolve names. The statistics unit has the same limit; without name resolution it cannot push.
- `claude-gateway` and its watch and statistics units start through `net-confine`, which limits TCP with Landlock and seccomp. The gateway connects only to ports 443 and 53 and binds only `claude.net.gatewayPort`, the watch unit connects only to 443 and 53, and the statistics unit only to the port of `claude.gateway.stats.push.url` and 53, with no TCP without a push. They cannot send signals to processes outside or use their abstract unix sockets, but can still end your processes through `prlimit`, with a low limit on CPU time. On a kernel that cannot do this they do not start, and no option turns it off.
- The allowed ports are open on any address, also on loopback and in the LAN, since Landlock's port rules have no address.
- These units can send UDP to any address.
- A `listen` without a bind still takes any free port of the ephemeral range (32768-60999 by default), except 54545 and 51121 where the NixOS module reserves them.
- A compromised gateway writes the answers of the models, so it can make a session write project files that host tools run later, or ask for a `host-run`.
- `claude-gateway usage`, `offer` and `reset` follow links among the account files, which the gateway writes. A token found that way goes only to `api.anthropic.com`.
- A FIFO among the account files makes these commands hang.
- A jail can replace `~/.claude/projects` or `~/.claude/task-sessions` with a link, which systemd follows when it binds the path read-only into the statistics unit. This can bring any directory that you can read into the unit's view, the gateway's account tokens included, since the masks go by path.
- The program takes only names from there, so the contents of files are exposed only when the unit is compromised.
- A directory behind such a link that holds a `<session id>.jsonl` of a recorded session gives its name to the report. Under `task-sessions` the file is named `<session id>` and the directory's name must have the form of a task id. No content is read.
- A link loop at either path can make that bind fail, which stops the statistics unit, push included, until the link is removed.
- F6 runs `claude-gateway offer` on the host with your rights.
- The watch unit connects to the tmux sockets in `$XDG_RUNTIME_DIR/claude-tmux` and `claude-task/*` to show the notice. Whoever controls that unit can run commands with your rights through them, and so still get both tokens; the port limits are no boundary for this unit.
- A process that can create a socket in those directories gets the watch unit's connection. A jail cannot reach them.

## Usage service

- A compromised machine can write only its own days, task sums and task names, and can read every machine's daily totals.
- It can also report false limits for any account, since the newest report wins.
- A compromised service sees the tokens presented to it.
- It can send a machine false days of the others, and false days of the machine itself where that has none, as after a reinstall.
- A compromised service or other machine can put text of its choice into account names in the report every session reads.
- Machines check what they download and only display it. The reset offer uses only its own requests to the provider.
- The metrics listener needs no token and shows account emails, machine names, project names, and task names and ids.
- A machine with a token can push the models, projects and tasks of other machines into `(other)` by uploading larger ones.
