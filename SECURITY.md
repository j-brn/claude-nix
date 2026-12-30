# Security limits

The jail narrows what a session can write. It does not control everything a host tool later does with those writes.

The most important limits:

- Host tools run content that the jail wrote with your rights, and host `git status`, `diff` or `commit` in a repository the jail wrote to can run jail code.
- With the git relay on, which is the default, any process in the jail can read and send out every repository that your SSH agent's keys can read on a listed host, without a prompt.
- An approved `host-run` command runs with your full rights, and an approved login as another user is a full shell.
- When `nix.settings.trusted-users` names your user or one of its groups, a session can make the Nix daemon run a script as root outside the jail.
- Every jail can read the org login's token in `~/.claude/.credentials.json`.

The [security chapter of the documentation](https://j-brn.github.io/claude-nix/security/) lists all limits, area by area. Its source in this repository is [`docs/src/security/index.md`](docs/src/security/index.md).
