# shellcheck shell=bash
# shellcheck disable=SC2154 # $out comes from the builder's environment.
# Install phase of claude-mem-marketplace, run from the unpacked source: copies the marketplace
# and the plugin into $out and patches the plugin for the store. profile/claude-mem.nix fills in
# the @…@ values with replaceVars and sources the result.

mkdir -p -- "$out/.claude-plugin"
jq '.plugins |= map(select(.name == "claude-mem") | .version = "@stamp@")' .claude-plugin/marketplace.json \
  >"$out/.claude-plugin/marketplace.json"
cp -R -- plugin "$out/plugin"
cd "$out/plugin" || exit
# Every skill of an enabled plugin loads into every session.
find skills -mindepth 1 -maxdepth 1 \
  ! -name mem-search ! -name smart-explore ! -name timeline-report \
  -exec rm -r -- {} +
# The hooks and the MCP server expect node and bun on PATH, which the
# user profile does not provide.
substituteInPlace hooks/hooks.json \
  --replace-fail 'export PATH=\"' 'export PATH=\"@nodeBinPath@:'
substituteInPlace .mcp.json \
  --replace-fail '"command": "node"' '"command": "@node@"'
# The worker trusts every loopback request, so a page in the jail's browser that rebinds
# its name to 127.0.0.1 could read the memory; only loopback Host names pass.
substituteInPlace scripts/worker-service.cjs \
  --replace-fail 'setupCors(){this.app.use(g7())}' "$(<@hostCheck@)"
# Hosted services must never be reached, whatever settings.json says; port 9 refuses the connection.
@unplugEndpoints@
@closeGates@
# The profile's enabledPlugins entry keeps the marketplace copy off; the store copy's scripts
# would take it as their own switch, so they look for a key the profile never sets.
substituteInPlace scripts/worker-service.cjs scripts/bun-runner.js \
  --replace-fail 'claude-mem@thedotmack' 'claude-mem@nix-store-copy'
jq '.version = "@stamp@"' @src@/plugin/.claude-plugin/plugin.json >.claude-plugin/plugin.json
substituteInPlace scripts/worker-service.cjs --replace-fail 'T7="@version@"' 'T7="@stamp@"'
# Fixed at build time: the environment, settings.json, PATH and ~/.claude/local are all
# writable from the jail and could select a CLI that skips the gateway.
substituteInPlace scripts/worker-service.cjs \
  --replace-fail 'function vo(t="SDK"){' 'function vo(t="SDK"){return"@observer@";'
# Claude Code treats an MCP tool as read-only only when it declares readOnlyHint, and plan
# mode prompts for every other call whatever the allow rules say.
substituteInPlace scripts/mcp-server.cjs \
  --replace-fail 'inputSchema:t.inputSchema}))}))' "$(<@readOnlyHint@)"
jq '.dependencies |= { zod }' @src@/plugin/package.json >package.json
mkdir -p -- node_modules/zod node_modules/tree-sitter-cli
tar -xzf @zod@ -C node_modules/zod --strip-components=1
printf '{"name":"tree-sitter-cli","version":"%s"}\n' "@treeSitterVersion@" \
  >node_modules/tree-sitter-cli/package.json
ln -s -- @treeSitter@ node_modules/tree-sitter-cli/tree-sitter
@grammarStubs@
# smart-explore only treats the markdown grammar as installed when this src directory exists.
mkdir -p -- "node_modules/@markdownGrammar@/tree-sitter-markdown/src"
printf '{"version":"%s"}\n' "@version@" >.install-version

if grep -rqF 'claude-mem@thedotmack' "$out"; then
  echo "claude-mem: the enabledPlugins key is still in the built plugin" >&2
  exit 1
fi
