# Security limits

The jail narrows what a session can write. It does not control everything a host tool later does with those writes.

## Network and SSH

- With the read relay on (the default), any process in the jail can read and send out every repository your SSH agent's keys can read on a listed host. There is no prompt and no owner allowlist, only a journal line under `claude-ssh-agent`.
- The relayed ssh runs on the host, so it reaches listed hosts the jail cannot, such as hosts on a VPN or the LAN.
- Stopping `claude-egress` deletes its nft table, which removes all egress filtering from running jails, including the block on private addresses.
- In `auto` SSH agent mode, git signatures pass without a prompt. A 30-minute approval in `confirm` mode does the same for that key in that session.
- An approved login as another user is a full shell. Nothing sees or limits what runs there, and connection sharing lets one approval carry several sessions.
- The filter refuses every request on a connection that OpenSSH marks as forwarded, and git signatures that `ssh` itself asks for, so agent forwarding from the jail does not work. A socket passed on with `ssh -R` still lists keys and raises login prompts. Another client, or `ssh -A` in a `docker build --ssh` step, is not caught and can still get signatures.
- The check that a login as another user comes from `ssh` only keeps containers out, because a session can forge the process name.
- Any jail can trigger `claude.jail.sshAgentUnlock` by listing keys, and the unlock window names no jail. In `auto` mode, unlocking then lets that jail sign without a prompt.
- Type the password only in a popup you opened with F7, and only once it is visible. Keys typed ahead, such as over a slow SSH link, can reach the pane: keys that arrive together with F7 go to whatever shows when the popup closes. Press F7 again for every new try. A jail sees keys appear in the agent, and with focus reporting also sees the popup open and close, so it can then draw a fake "wrong password" popup.
- The notice `Keys locked: press F7, then type in the popup` can be forged. Any jail can raise it on all sessions, and it names none. It can stay for the whole `claude.jail.promptTimeout` although the command that caused it is gone.
- When a listing is still waiting at the end of that timeout, the session's SSH agent filter starts no unlock program, and so raises no notice, until keys were seen again; F7 still works. When every caller left before the end, the next listing after it starts the program again, so a jail that lists and disconnects can raise the notice once per timeout without end.
- Close the popup with Esc and read what is below it before the next key, since keys typed after it has closed go there. A host prompt there waits for a new quiet second when tmux reports that the popup closed. tmux sends no such report while a second terminal shows the same session, and none into a child's view. A prompt below an open popup can expire. If the popup's program cannot start, your keys go to the pane.
- The password passes through the configured program.
- An approved `host-run` command gets `CLAUDE_UNLOCK_UNTIL` and can send notices to the private tmux servers.
- Fetches sent over HTTPS by `claude.jail.httpsFetch` rest on the web PKI instead of the pinned host key, and you no longer see them.
- The `httpsFetch` rules match names by case, so an exception spelled differently from the remote URL is fetched over HTTPS.
- Containers can reach greetd's socket under `/run`, and `/run/systemd/resolve.hook/` stays visible to them.
- The masks that hide host sockets and secrets from `claude-docker` lapse when a service recreates its directory, until `claude-docker` restarts. The docker, GitLab, claude-mem sync and IDE MCP filter services mask the system-wide agenix, `/run/keys` and sops-nix directories; `claude-gateway` does not, since its key file may lie there. The IDE MCP filter can still read the directories of Home Manager's sops-nix and agenix modules (`$XDG_RUNTIME_DIR/secrets.d`, `~/.config/sops-nix`, `$XDG_RUNTIME_DIR/agenix`, `$XDG_RUNTIME_DIR/agenix.d`).

## Loopback ports

- The egress filter refuses new connections to the gateway, GitLab MCP, claude-mem sync and IDE ports when the listener runs in a top-level cgroup other than `user.slice`. Any process of any logged-in user can still stand in while the real service is down.
- Jail-written code that a host tool runs, and approved `host-run` commands, can listen on those ports with your rights.
- A container or build can hold one of those ports so the real service cannot start.
- Your programs and the `/ide` relay can reach any other loopback port a container or build takes, including ports named by IDE lock files.
- The listener rule is absent for running jails while `claude-egress` is stopped, or after a failed first reload. It misses listeners in the root cgroup, and another table's `notrack` rule bypasses it.
- Any jail can name any project that is open in the IDE under `claude.projectsDir`.
- The IDE filter checks a path before the IDE opens it, so the target can change in between.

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

## Git

- Host `git status`, `diff` or `commit` in a repository the jail wrote to can still run jail code, through nested repositories or submodules.
- A read-only mount in a running jail is lost when a host program replaces the mounted file, as host `git config`, `git remote add` and `git push -u` do with `.git/config`. That jail can then write the file until it is restarted.
- `.git/modules`, and worktrees, nested repositories and submodules created during a session, are not guarded.
- A `core.hooksPath` or `include.path` that points into a jail-writable path is not guarded.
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
- The guards match only listed commands, so `git rebase`, `git cherry-pick`, `git revert`, `git tag -s` and `nix copy --to ssh://` pass. Guards on edits do not see writes made through Bash.
- Read-only agents such as `scout` have `Bash`. The Bash guard stops common commits, pushes and deploys, but only their instructions keep them from writing files.

## Host prompts

- An approved `host-run` command runs with your full rights and can tamper with later prompts.
- The host command broker drops variables such as `KUBECONFIG` that name jail-writable paths, which in a discovery task include the whole projects directory. An approved command can then hit its default target.
- An approved `host-run` command gets no `LD_*` variable of the launching shell. A command that needs one has to set it itself, as in `LD_LIBRARY_PATH=… command`, which the prompt then shows.
- The `claude.jail.sshAgentUnlock` program gets a cleared environment, because the `PATH` or `BASH_ENV` of the launching shell can point into a directory a jail can write. It gets `HOME`, `USER`, `LANG`, `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME` and `GNUPGHOME`, plus `TERM` on F7, or `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `DBUS_SESSION_BUS_ADDRESS` and `CLAUDE_UNLOCK_UNTIL` from the SSH agent filter.
- Terminals that reorder right-to-left text can show a command differently from what runs. Deny it if unsure.
- The reason an SSH, `host-run` or `jail-job` prompt shows is written by the session and is not checked.
- Rows of a `host-run` or `jail-job` prompt that start with `»` are quoted text, such as the command, directory and reason.
- A terminal prompt that fits starts with Allow selected, so Enter approves it once no key has arrived for a second. In a taller one Allow can be chosen only once the last row is on screen, and is then already selected, so an Enter meant to go on approves after a quiet second. Reaching the last row means the text was sent to the terminal, not that it was shown or read: with fast paging on a slow link, tmux can drop the pages in between. A prompt also takes over the terminal while you type in the F9 shell, so look at the screen before Enter.
- The session's screen that a prompt can show is the one from when the prompt appeared.
- A terminal that attaches to a `claude-meta` session, sends Enter and disconnects within some tens of milliseconds can still answer a prompt open in a child's view (F12).

## Sessions and the host shell

- A session outlives its terminals and keeps its SSH agent filter, host command broker and network until Claude exits.
- The F9 shell has your rights and starts in a directory the jail can write, or in your home directory when that one was moved or replaced by a symlink. Your shell configuration runs there before you type anything. A prompt such as starship runs `git status`, which runs a filter command from a `.git` that the jail made in the subdirectory the session was launched in. direnv, once you allowed the `.envrc`, loads files under `.direnv` that the jail can write. That code has your rights, and so root where `sudo` asks for no password.
- The shell and what runs in it end when Claude exits, which the jail can cause at any time, so run nothing there that must not be interrupted.
- Text you copy from Claude's pane into the shell runs with your rights.
- While no shell is open, Claude's pane has no label, so Claude can draw a shell and its label too. Trust a shell only after you pressed F9 and see both labels.
- The jail's tmux has `escape-time 0`, so on a slow link a function key that arrives in parts can be typed as text into the active pane, also the host shell. An outer tmux of yours with `escape-time 0` can cause the same.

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
- A launch records only the path of the brief, so the brief can still change after you approve it.
- A confirmed member repository gets folder trust, and all later child sessions of the task can read it.
- The rules for child sessions on pushes and on work on a remote host are instructions, not hooks. Only the SSH login prompt enforces anything, and the question about a push shows the remote's name, not its URL.
- A repository's main and line sessions can all write the whole repository. Only instructions keep a line session in its own worktree.
- Sessions of one repository share Claude Code's per-directory state and memory.
- A `.git` or bare repository the meta orchestrator creates in the task directory can run code in an approved host command there.
- Task status, the panel, `--list` and `claude-attach` show what jails wrote, so they can be wrong. `--clear` trusts it to decide which tasks are finished.
- The meta orchestrator runs a deploy, a switch of this machine or a procedure on a remote host when you give it that run. Its rules for this are instructions, not hooks. The host prompt shows the command, not what it does to the target, and the effects you approve in the session reach you as the session reports them.
- A deploy tool that an approved host command runs executes the pushed repository's code with your rights. It runs from a fresh clone outside every jail, so ignored files a child session left in a working tree do not reach it, but whatever was pushed does.

## Model routing

- With `claude.gateway.default` on, every session without `CLAUDE_GATEWAY=0` gets the gateway's key file and shares the gateway's accounts.
- The gateway does not keep providers apart. Any session with its key can use every signed-in account by model name, so a Hetzner session can reach Anthropic, and the reverse. Codex is also reachable through routes that take no model name, which send the session's data to that provider.
- Claude model names go only to Claude accounts, with two exceptions: `claude-fable-5-dd-<reversed id>` is decoded to the model it encodes, and Codex's realtime route accepts any name that contains `realtime-preview`.
- `claude-gateway reset` runs on the host only, but every jail, also of a gateway or Hetzner session, can read the org login's token in `~/.claude/.credentials.json` and could call the same endpoint. The usage and reset endpoints are undocumented and can change.
- With `claude.gateway.watch.enable` or `claude.gateway.stats.enable` on, every jail can read `~/.local/state/claude-gateway/report`, the only part of the gateway's state bound for it. `limits.txt` is there only with `watch` and holds the emails, organization names, limits and grant ids of the signed-in accounts. The gateway can write that directory, so a compromised gateway can put its own files there, account tokens included.
- `claude-gateway login` prints the provider tool's output without filtering control characters.
- Under the Hetzner preset a small model judges auto mode permissions, through an undocumented variable that an update may drop.
- A session started without the jail launcher gets no preset variables, so no pinned models or routes.
