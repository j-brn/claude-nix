# shellcheck shell=bash
# Shared by the review helpers, which set TOOL and PORT; pkgs/review.nix joins it in front of each.

err() {
  printf '%s\n' "$*" >&2
}

# fail <container> <reason>: removes the container and exits.
fail() {
  local name=$1

  err "$TOOL: $2; container removed. Its log:"
  docker logs "$name" 2>&1 >/dev/null | tail -n 20 >&2 || true
  docker rm -f "$name" >/dev/null
  exit 1
}

container_name() {
  printf '%s-' "$TOOL"
  printf '%s' "$1" | sha256sum | cut -c1-12
}

running() {
  docker container inspect --format '{{.State.Running}}' "$1" 2>/dev/null || true
}

hex() {
  od -An -vtx1 -N"$1" /dev/urandom | tr -d ' \n'
}

load_image() {
  local image=$1 stream=$2

  docker image inspect "$image" >/dev/null 2>&1 || "$stream" | docker load >&2
}

review_url() {
  printf 'http://%s.localhost:%s/?t=%s\n' "$1" "$2" "$3"
}

host_port() {
  local name=$1 port

  port=$(docker port "$name" "$PORT")
  port=${port%%$'\n'*}
  port=${port##*:}
  [[ $port =~ ^[0-9]+$ ]] || {
    err "$TOOL: no published port for $name."
    return 1
  }
  printf '%s\n' "$port"
}

container_env() {
  docker container inspect --format '{{json .Config.Env}}' "$1" |
    jq -r --arg k "$2=" '.[] | select(startswith($k)) | ltrimstr($k)'
}
