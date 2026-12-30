# shellcheck shell=bash
# Shared by the review helpers, which set TOOL, PORT and PREFIX, the start of their settings' names;
# pkgs/review.nix joins it in front of each.

# With the relay on, localOnly is judged by a directory's repository, which these would override.
[[ -z ${REVIEW_HOST:-} ]] || unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_CEILING_DIRECTORIES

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

# 16 random bytes as 22 base64url characters, which may start with '-'.
new_token() {
  head -c 16 /dev/urandom | basenc --base64url | tr -d '='
}

load_image() {
  local image=$1 stream=$2

  docker image inspect "$image" >/dev/null 2>&1 || "$stream" | docker load >&2
}

# has_git <dir>: whether <dir> or a directory above it has a .git.
has_git() {
  local dir

  dir=$(realpath -m -- "$1")
  until [[ -e $dir/.git || -L $dir/.git ]]; do
    [[ -n $dir && $dir != / ]] || return 1
    dir=${dir%/*}
  done
}

# excluded <dir>: whether claude.review.localOnly covers the repository of <dir>, or <dir> itself outside of one.
excluded() {
  local top common entry path unreadable=

  top=$(git -C "$1" rev-parse --show-toplevel 2>/dev/null) || top=$1
  # A linked worktree shares this directory with the main worktree, which has it at .git.
  common=$(git -C "$1" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || { common=$top unreadable=1; }
  # A repository that git cannot read may be a covered one.
  [[ -z $unreadable ]] || has_git "$1" || unreadable=

  while IFS= read -r entry; do
    [[ -n $entry ]] || continue
    [[ -z $unreadable ]] || return 0
    entry=$(realpath -m -- "$entry")

    for path in "$top" "$common"; do
      path=$(realpath -m -- "$path")
      [[ $path != "$entry" && $path != "$entry"/* ]] || return 0
    done
  done <<<"${REVIEW_LOCAL_ONLY:-}"
  return 1
}

# review_mode <dir>: `public` when the review of <dir> may go through the relay, otherwise `excluded` or `local`.
review_mode() {
  if [[ -z ${REVIEW_HOST:-} || ${CLAUDE_REVIEW:-} == local ]]; then
    echo local
  elif excluded "$1"; then
    echo excluded
  else
    echo public
  fi
}

# control <method> <id> [curl option...]: asks the local review tunnel and prints the HTTP status.
control() {
  # shellcheck disable=SC2153 # pkgs/review.nix sets REVIEW_PORT; it is no misspelt REVIEW_HOST.
  curl -s -o /dev/null -w '%{http_code}' --noproxy '*' --max-time 10 -X "$1" -H 'Authorization: Bearer claude-jail' \
    "${@:3}" "http://127.0.0.1:$REVIEW_PORT/v1/reviews/$2"
}

# register <id> <port> <frame label or ''>: succeeds once the review is reachable through the relay.
register() {
  local body="\"port\":$2"

  [[ -z $3 ]] || body+=",\"frame\":\"$3\""
  [[ $(control PUT "$1" --json @- <<<"{$body}") == 200 ]]
}

# deregister <container>: takes a review off the relay. Succeeds without a relay or a public host, or when the
# tunnel confirms it.
# The tunnel also drops a review whose port refuses, so callers that end the container ignore a failure.
deregister() {
  local public_host id

  [[ -n ${REVIEW_HOST:-} ]] || return 0
  public_host=$(container_env "$1" REVIEW_PUBLIC_HOST 2>/dev/null) || return
  [[ -n $public_host ]] || return 0
  id=$(container_env "$1" "${PREFIX}_ID" 2>/dev/null) || return
  [[ $(control DELETE "$id") == 204 ]]
}

# print_access <container> <port> <mode>: the page's URL on stdout and, unless it leads through the relay,
# the tunnel command for a browser on another machine on stderr.
print_access() {
  local LC_ALL=C host=$HOSTNAME id token frame

  id=$(container_env "$1" "${PREFIX}_ID")
  token=$(container_env "$1" "${PREFIX}_TOKEN")

  if [[ $3 == public && $(container_env "$1" REVIEW_PUBLIC_HOST) == "$REVIEW_HOST" ]]; then
    frame=$(container_env "$1" "${PREFIX}_FRAME")

    if register "$id" "$2" "$frame"; then
      printf 'https://%s/%s/?t=%s\n' "$REVIEW_HOST" "$id" "$token"
      return
    fi
    err "$TOOL: the review relay did not answer, so this is the local URL."
  fi
  [[ $3 != excluded ]] || err "$TOOL: claude.review.localOnly keeps this review on this machine."

  # The command is pasted into a shell, so any other name becomes a placeholder.
  [[ $host =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || host=HOST
  err "$TOOL: to open the URL on another machine, run there: ssh -N -L $2:127.0.0.1:$2 $host"
  printf 'http://%s.localhost:%s/?t=%s\n' "$id" "$2" "$token"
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
