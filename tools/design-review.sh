# shellcheck shell=bash
# design-review publish|wait|status|finish <task dir>: a design page in the sandboxed docker daemon.
# publish takes the manifest on stdin and prints the URL on stdout and, unless it leads through the review relay,
# the SSH tunnel command for it on stderr.
# status prints {"state":"open"|"approve"|"feedback"|"gone",...} at once, also when the page is gone.
# Task directories live below ~/.cache/claude-design/.
set -euo pipefail

umask 077
LC_ALL=C
readonly TOOL=design-review
readonly PORT=4967
readonly PREFIX=DR

remove_exited() {
  local container
  local -a exited

  mapfile -t exited < <(docker ps -aq --filter label=design-review --filter status=exited)

  for container in "${exited[@]}"; do
    deregister "$container" || true
  done
  ((${#exited[@]} == 0)) || docker rm "${exited[@]}" >/dev/null || true
}

# end_page <container> <state>: ends the page and removes its container.
end_page() {
  [[ $2 != true ]] || docker exec "$1" design-review-server ctl finish >&2 || true
  deregister "$1" || true
  docker rm -f "$1" >/dev/null
}

# replace_file <dir> <name> <content>: writes <dir>/<name> atomically.
replace_file() {
  local tmp

  tmp=$(mktemp -- "$1/.$2.XXXXXX") || return

  if ! { printf '%s\n' "$3" >"$tmp" && mv -fT -- "$tmp" "$1/$2"; }; then
    rm -f -- "$tmp"
    return 1
  fi
}

# save_verdict <dir> <result line or ''>: keeps an approval or feedback in <dir>, where it outlives the page.
save_verdict() {
  jq -e '.verdict == "approve" or .verdict == "feedback"' >/dev/null 2>&1 <<<"$2" || return 0
  replace_file "$1" verdict.json "$2" || err "design-review: the verdict could not be saved in $1."
}

# saved_status <dir>: the status of a page that is gone.
saved_status() {
  local file=$1/verdict.json

  [[ -f $file && ! -L $file ]] && jq -cse 'select(length == 1) | .[0]
    | select((.verdict == "approve" or .verdict == "feedback") and (.revision | type == "number"))
    | {state: .verdict, revision, result: .}' "$file" 2>/dev/null && return
  echo '{"state":"gone"}'
}

publish() {
  local name=$1 dir=$2 manifest mode state public_host token id frame port revision
  local -a public=()

  [[ -d $dir ]] || {
    err "design-review: $dir is not a directory."
    exit 1
  }
  manifest=$(cat)
  jq -e 'type == "object"' >/dev/null 2>&1 <<<"$manifest" || {
    err "design-review: the manifest on stdin is not a JSON object."
    exit 1
  }
  replace_file "$dir" review.json "$manifest" || exit 1
  # A new page counts its revisions from 1 again.
  rm -f -- "$dir/verdict.json"
  remove_exited
  mode=$(review_mode "$PWD")
  state=$(running "$name")

  # A revision that stays local never enters a container that the relay can reach.
  if [[ $state == true && $mode != public ]]; then
    public_host=$(container_env "$name" REVIEW_PUBLIC_HOST)
    [[ -z $public_host ]] || {
      end_page "$name" "$state"
      state=
    }
  fi

  case $state in
    true) ;;
    false) docker rm "$name" >/dev/null ;&
    *)
      load_image "$DESIGN_REVIEW_IMAGE" "$DESIGN_REVIEW_IMAGE_STREAM"

      if [[ $mode == public ]]; then
        export REVIEW_PUBLIC_HOST=$REVIEW_HOST REVIEW_PUBLIC_FRAME_HOST=$REVIEW_FRAME_HOST
        public=(-e REVIEW_PUBLIC_HOST -e REVIEW_PUBLIC_FRAME_HOST)
      fi
      token=$(new_token)
      id=$(hex 8)
      frame=$(hex 16)
      DR_TOKEN=$token DR_ID=$id DR_FRAME=$frame DR_TASK=${dir##*/} docker create --name "$name" --label design-review \
        -p "$PORT" -e DR_TOKEN -e DR_ID -e DR_FRAME -e DR_TASK "${public[@]}" "$DESIGN_REVIEW_IMAGE" >/dev/null
      docker start "$name" >/dev/null
      ;;
  esac
  port=$(host_port "$name") || fail "$name" "the page container published no port"
  docker cp "$dir/." "$name:/data/incoming" >&2
  revision=$(docker exec "$name" design-review-server ctl publish)
  # A pending wait may have saved a verdict on the revision before.
  rm -f -- "$dir/verdict.json"
  err "revision $revision published"
  print_access "$name" "$port" "$mode"
}

wait_review() {
  local name=$1 dir=$2 task=${2##*/} line rc=0

  [[ $(running "$name") == true ]] || {
    deregister "$name" || true
    err "design-review: no page for $task"
    exit 1
  }
  line=$(docker exec "$name" design-review-server ctl wait) || rc=$?

  if [[ -n $line ]]; then
    save_verdict "$dir" "$line"
    printf '%s\n' "$line"
  fi
  ((rc != 0)) || return 0
  [[ $(running "$name") == true ]] || {
    deregister "$name" || true
    err "design-review: no page for $task"
  }
  exit 1
}

status() {
  local name=$1 dir=$2 line

  if [[ $(running "$name") == true ]]; then
    if line=$(docker exec "$name" design-review-server ctl status); then
      save_verdict "$dir" "$(jq -c '.result // empty' <<<"$line")"
      printf '%s\n' "$line"
      return
    fi
    [[ $(running "$name") != true ]] || exit 1
  fi
  saved_status "$dir"
}

finish() {
  local name=$1 dir=$2 state

  state=$(running "$name")
  [[ -z $state ]] || end_page "$name" "$state"
  remove_exited

  [[ -f $dir/review.json && ! -L $dir/review.json ]] || return 0
  [[ ! -e $dir/PRODUCT.md && ! -L $dir/PRODUCT.md && ! -e $dir/DESIGN.md && ! -L $dir/DESIGN.md ]] || return 0
  [[ -L $dir ]] || rm -rf -- "$dir"
}

main() {
  local base dir name

  [[ $# == 2 && $1 =~ ^(publish|wait|status|finish)$ && -n $2 ]] || {
    err "usage: design-review publish|wait|status|finish <task dir>"
    exit 2
  }
  base=$(realpath -m -- "$HOME/.cache/claude-design")
  dir=$(realpath -m -- "$2")
  [[ ! -L $HOME/.cache/claude-design && $dir == "$base"/* && ${dir#"$base"/} != */* ]] || {
    err "design-review: $2 is not a task directory below ~/.cache/claude-design/."
    exit 2
  }
  [[ ${dir##*/} =~ ^[A-Za-z0-9._-]{1,128}$ ]] || {
    err "design-review: the task directory's name may hold only A-Z, a-z, 0-9, \".\", \"_\" and \"-\", at most 128 bytes."
    exit 2
  }
  name=$(container_name "$dir")
  docker info >/dev/null 2>&1 || {
    err "design-review: the docker daemon is not reachable${DOCKER_HOST:+ at $DOCKER_HOST}."
    exit 1
  }

  case $1 in
    publish) publish "$name" "$dir" ;;
    wait) wait_review "$name" "$dir" ;;
    status) status "$name" "$dir" ;;
    finish) finish "$name" "$dir" ;;
  esac
}

main "$@"
