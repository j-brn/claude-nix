# Loopback ports

## What to do

The `ssh -L` command of a review page is output of a session, so read it before you run it on the other machine.

## Who can listen on the forwarded ports

The egress filter refuses new connections to the gateway, GitLab MCP, claude-mem sync, review tunnel and IDE ports when the listener runs in a top-level cgroup other than `user.slice`. Any process of any logged-in user can still stand in while the real service is down.

Jail-written code that a host tool runs, and approved `host-run` commands, can listen on those ports with your rights.

A container or build can hold one of those ports so the real service cannot start.

The listener rule is absent for running jails while `claude-egress` is stopped, or after a failed first reload. It misses listeners in the root cgroup, and another table's `notrack` rule bypasses it.

## Other ports

Your programs and the `/ide` relay can reach any other loopback port a container or build takes, including ports named by IDE lock files.

## IDE access

Any jail can name any project that is open in the IDE under `claude.projectsDir`.

The IDE filter checks a path before the IDE opens it, so the target can change in between.

## Review pages over SSH

The `ssh -L` command of a review page opens its port on the other machine's loopback too, where only the token in the URL keeps other users out.
