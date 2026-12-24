#!/usr/bin/env bash
# Checks that the wrapped GitLab MCP server, started with a dummy token, serves exactly the expected tools.
# Run with TMPDIR set: the dummy token file goes there.
set -euo pipefail

server_bin=$1 expected=$2
port=18599

mcp() {
  curl -sS --fail-with-body "http://127.0.0.1:${port}/mcp" \
    -H 'Authorization: Bearer check' -H 'Content-Type: application/json' \
    -H 'Accept: application/json, text/event-stream' "$@"
}

echo dummy >"$TMPDIR/token"
GITLAB_PERSONAL_ACCESS_TOKEN_FILE="$TMPDIR/token" STREAMABLE_HTTP_AUTH_TOKEN=check PORT=$port \
  GITLAB_TOOLS=get_project_variable \
  GITLAB_API_URL=https://gitlab.invalid "$server_bin" &
server=$!

for _ in {1..150}; do
  curl -s -o /dev/null "http://127.0.0.1:${port}/health" && break
  sleep 0.2
done
session=$(mcp -o /dev/null -w '%header{mcp-session-id}' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"check","version":"0"}}}')
tools=$(mcp -H "mcp-session-id: $session" -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' |
  sed -n 's/^data: //p' | jq -r '.result.tools[].name' | LC_ALL=C sort)
kill "$server"
# Upstream ignores a deny regex it deems unsafe, so only the served list proves the policy.
diff -- "$expected" <(printf '%s\n' "$tools")
