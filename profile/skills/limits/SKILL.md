---
name: limits
description: Show the claude.ai subscription limits of the gateway accounts. Use on /limits.
disable-model-invocation: true
allowed-tools: Bash(host-run --reason 'Show the subscription limits of the gateway accounts for /limits' 'claude-gateway usage' 2>&1)
---

!`host-run --reason 'Show the subscription limits of the gateway accounts for /limits' 'claude-gateway usage' 2>&1`

Show the output above to the user as it is, and nothing else.
