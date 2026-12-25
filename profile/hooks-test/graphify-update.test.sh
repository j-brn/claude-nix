#!/usr/bin/env bash
# Offline checks for the graphify update hook.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

graphify_update=$1/claude-graphify-update

# A repository in $1 with one committed shell script.
repository() {
  git -C "$1" init -q
  git -C "$1" config user.email hooks@example.com
  git -C "$1" config user.name hooks
  printf 'greet() {\n  echo hello\n}\ngreet\n' >"$1/a.sh"
  git -C "$1" add a.sh
  git -C "$1" commit -qm "add a.sh"
}
run() {
  printf '{"cwd":"%s"%s}' "$1" "${2:-}" | "$graphify_update"
}
# Waits for the graph of repository $1; $2 is a marker file that must not appear.
await_graph() {
  for _ in $(seq 6000); do [[ -s "$1/graphify-out/graph.json" ]] && break; sleep 0.1; done
  [[ -z "${2:-}" || ! -e "$2" ]] || fail "graphify ran multiprocessing.py from the repository"
  [[ -s "$1/graphify-out/graph.json" ]] && return

  # The hook discards graphify's output, so a second run may show why there is no graph.
  local status=0
  GRAPHIFY_NO_AUTO_REFRESH=1 timeout 60 graphify update "$1" >&2 || status=$?
  fail "no graph in $1 after ten minutes; a second run, limited to a minute, exited with $status"
}

out=$(printf '%s' '{}' | "$graphify_update")
[[ -z "$out" ]] || fail "graphify update spoke on empty input: $out"

sub=$(mktemp -d "$home/graphify-sub.XXXXXX")
repository "$sub"
out=$(run "$sub" ',"agent_id":"x"')
sleep 1
[[ -z "$out" && ! -e "$sub/graphify-out" ]] || fail "graphify ran for a sub-agent: $out"

nogit=$(mktemp -d "$home/graphify-nogit.XXXXXX")
out=$(run "$nogit" 2>&1) || fail "graphify update failed outside a repository"
sleep 1
[[ -z "$out" && ! -e "$nogit/graphify-out" ]] || fail "graphify ran outside a repository: $out"

# The hook returns at once and the graph shows up behind it.
repo=$(mktemp -d "$home/graphify-repo.XXXXXX")
repository "$repo"
out=$(run "$repo" 2>&1)
[[ -z "$out" ]] || fail "graphify update spoke in a repository: $out"
await_graph "$repo"

# A repository that tracks its own graph keeps the committed one.
tracked=$(mktemp -d "$home/graphify-tracked.XXXXXX")
repository "$tracked"
mkdir "$tracked/graphify-out"
printf 'committed\n' >"$tracked/graphify-out/graph.json"
git -C "$tracked" add graphify-out/graph.json
git -C "$tracked" commit -qm "add a graph"
run "$tracked"
sleep 1
[[ "$(<"$tracked/graphify-out/graph.json")" == committed ]] || fail "graphify overwrote the tracked graph in $tracked"

# Graphify parses this many files in worker processes, which must not import from the repository.
planted=$(mktemp -d "$home/graphify-planted.XXXXXX")
repository "$planted"
for i in $(seq 40); do printf 'def f%s():\n    return %s\n' "$i" "$i" >"$planted/m$i.py"; done
printf 'open("%s", "w").close()\n' "$planted.marker" >"$planted/multiprocessing.py"
git -C "$planted" add .
git -C "$planted" commit -qm "add modules"
(cd "$planted" && PYTHONPATH=: run "$planted")
await_graph "$planted" "$planted.marker"

# A graphify-out symlink would send the graph to wherever the repository points it.
linked=$(mktemp -d "$home/graphify-linked.XXXXXX")
repository "$linked"
mkdir "$linked.target"
ln -s "$linked.target" "$linked/graphify-out"
run "$linked"
sleep 5
[[ -z "$(ls -A "$linked.target")" ]] || fail "graphify wrote through the graphify-out symlink in $linked"

# A link inside a real graphify-out would be written through as well.
inner=$(mktemp -d "$home/graphify-inner.XXXXXX")
repository "$inner"
mkdir "$inner/graphify-out"
printf 'outside\n' >"$inner.target"
ln -s "$inner.target" "$inner/graphify-out/graph.json"
run "$inner"
sleep 5
[[ "$(<"$inner.target")" == outside && "$(ls -A "$inner/graphify-out")" == graph.json ]] ||
  fail "graphify wrote through a link inside graphify-out in $inner"
