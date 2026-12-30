# Guard hooks

The SSH reason and subagent Bash guards are guardrails only. These get past them:

- scripts and `bash -c`
- aliases and full paths
- most wrappers
- a heredoc fed to `bash`
- `"$(ssh …)"`
- unusual quoting

Some `gh` calls that write to GitHub, also some `gh api` calls, get past the Bash guard.

The guard that denies `git stash`, `git gc`, `git prune` and `git worktree prune` in child sessions catches common forms only. Git can still start its own automatic gc.

The guards match only listed commands, so `git rebase`, `git cherry-pick`, `git revert`, `git tag -s` and `nix copy --to ssh://` pass. Guards on edits do not see writes made through Bash.

Read-only agents such as `scout` have `Bash`. The Bash guard stops common commits, pushes and deploys, but only their instructions keep them from writing files.
