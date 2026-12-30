# Persistence and host tools

## What to do

Do not start `claude`, `claude-meta`, `claude-attach` or the launchers they start from a shell where an `LD_*` variable names a directory a jail can write.

## What a session can leave behind

The jail can write a repository's `.claude/settings*.json` and `.mcp.json`, including the keys that approve MCP servers.

It can write `~/.claude-mem`, plugin data and other sessions' project memory, and all jails share `~/.cache/claude-jail`.

`~/.claude/handoffs` is shared and writable, so one session can leave a handoff that the next session in another repository follows.

## Read-only files and directories

A hard link or symlink that already exists in a read-only directory stays as it is.

The read-only mount of `~/.claude/settings.json` or `CLAUDE.md` is removed when a host program other than activation replaces the file, and that of a directory when Home Manager removes it because its last entry was dropped. Activation removes a file's mount too, with a warning, when the file has a second hard link. Keys a jail added to `settings.json` survive activations.

`~/.claude.json` can change between the launcher's MCP server check and Claude Code reading it.

## Host tools run what the jail wrote

Host tools run jail-written content with your rights, for example direnv's cached files and cargo or rust-analyzer build scripts.

## `LD_*` variables

`claude`, `claude-meta`, `claude-attach` and the launchers they start still load what an `LD_*` variable of your shell names, because the dynamic linker reads the variable before their first instruction runs. Once running, the launchers, the host command broker and the SSH agent filter remove these variables from their own environment or rename them, so the tmux servers, the F9 shell and the other host programs they start get no `LD_*` variable.

An `LD_*` variable listed in `claude.jail.passEnv` keeps its value in a session's jail. It is already in effect in the jail's first program, so what it names is loaded before that program checks the mounts and replaces the host's `/dev/pts`.

## `crane-cargo` records

`crane-cargo` and its `cargo` wrapper reuse plans and bases recorded in `crane-cargo/records/` in the cache directory (`$XDG_CACHE_HOME`, else `~/.cache`). Jails share them when `XDG_CACHE_HOME` is unset or names a directory several jails bind. When it is unset, the host's `cargo` does not read them.

A session can plant a plan that makes another jail's `cargo run` start its program, or `cargo test` report a false pass. The host's records are exposed if `XDG_CACHE_HOME` names a host directory the jail binds writable at the same path. `cargo run --evaluate --base none` ignores recorded plans and bases.

## `agent-sweep`

`agent-sweep` runs git in every repository below its directory, and git runs the filters a repository configures.

The filters cannot write below that directory.

The timer's service also closes off the network and the rest of the home directory. A manual run does not: a planted filter can then read your whole home directory, write to it outside the swept directory and use the network.

The timer's service can read the job records, the job logs and the session records, but the git filters of a repository cannot.

A session can keep `agent-sweep` from working, for example with a git filter that leaves processes behind or fills shared memory. That costs disk space, not data.

### Repositories of running jobs and sessions

`agent-sweep` removes no build output and no worktree in the repository of a `jail-job` or a session that was running when the sweep began, including worktrees nested in it. A session that stays open in a main checkout therefore keeps the worktrees nested in it from being swept. A linked worktree outside the repository's directory is swept as usual, and so are repositories that a session can only read. If you rename the repository's directory while the job or session runs, `agent-sweep` no longer recognises it.

It reads from the cgroup of the job's or session's unit whether it runs. This covers every process of the job or session, because its command is process 1 of its PID namespace, so none of its other processes outlives it. The repository comes from the record the host wrote. For a session, the launcher writes that record to `$XDG_RUNTIME_DIR/claude-session`, which no jail can reach, and does not start the session without it.

`agent-sweep` sweeps nothing at all, and says so, in these cases:

- it cannot read the record of a running job or session
- a unit that is neither a job nor a session runs in `claude.slice`
- `XDG_RUNTIME_DIR` is not set
- the user manager's cgroup is missing

For the timer, that message is in the journal. A session started by a version without session records has none, so it stops every sweep until it ends.

### Limits of the busy check

For a job or session that starts during a sweep, and for a repository that a session can only read, only the idle rule and cargo's locks protect build output. The same holds in the hourly run of the timer's service for processes outside jobs and sessions, such as an editor or a shell in a worktree. A manual run sees those.

A hostile jail can start a process in the cgroup of a job or session whose unit is still loaded, so that its repository still counts as busy after it has ended. That costs disk space, not data.

## Nix daemon, GPU and Graphify

The jail reaches the Nix daemon as your user. When `nix.settings.trusted-users` names your user or one of its groups, for example `@wheel`, a session can make the daemon run a script as root, outside the jail.

`CLAUDE_GPU=1` exposes the NVIDIA kernel driver to the jail. It keeps CUDA's compiled kernels in the cache all jails share, so one jail can change what another runs on the GPU.

A session start runs Graphify over the repository's content inside the jail. The graph in `graphify-out/` comes from that content, so it is untrusted data. A repository can commit its own graph, which the hook leaves alone and only the instructions tell agents not to use.
