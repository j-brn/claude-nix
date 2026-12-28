# human-review: show a diff in difit, behind a token proxy in a container of the sandboxed docker daemon.
# `start [rev]` prints the review URL on stdout and the SSH tunnel command for it on stderr,
# `wait` prints the result as one JSON line, `finish` ends the review.
set -euo pipefail

umask 077
readonly TOOL=human-review
readonly PORT=4966

# Without `..` in $2 the diff covers the working tree and untracked files, through the index entries
# without the flags and stat data that hide edits.
write_diff() {
  local top=$1 rev=$2 dir=$3
  local -a git=(git --no-replace-objects -c core.fsmonitor=false -c core.ignoreStat=false -c core.commitGraph=false -c core.splitIndex=false -C "$top")

  if [[ $rev == *..* ]]; then
    "${git[@]}" diff --no-ext-diff --no-textconv --no-color --default-prefix --ignore-submodules=none "$rev" -- >"$dir/review.diff"
    return
  fi
  "${git[@]}" ls-files -s -z | GIT_INDEX_FILE=$dir/index "${git[@]}" update-index -z --index-info
  GIT_INDEX_FILE=$dir/index "${git[@]}" add -N -- .
  GIT_INDEX_FILE=$dir/index "${git[@]}" diff --no-ext-diff --no-textconv --no-color --default-prefix --ignore-submodules=none "$rev" -- >"$dir/review.diff"
}

start_review() {
  local name=$1 top=$2 rev=$3 running token id port deadline

  [[ $rev != -* ]] || {
    err "human-review: rev must not start with '-'."
    exit 2
  }
  running=$(running "$name")

  case $running in
    true)
      id=$(container_env "$name" HR_ID)
      token=$(container_env "$name" HR_TOKEN)
      port=$(host_port "$name")
      print_access "$id" "$port" "$token"
      err "human-review: a review is already running; use wait or finish."
      exit 1
      ;;
    false) docker rm "$name" >/dev/null ;;
  esac
  tmp=$(mktemp -d)
  trap 'rm -rf -- "$tmp"' EXIT
  write_diff "$top" "$rev" "$tmp"
  [[ -s $tmp/review.diff ]] || {
    err "human-review: nothing to review."
    exit 1
  }
  load_image "$HUMAN_REVIEW_IMAGE" "$HUMAN_REVIEW_IMAGE_STREAM"

  token=$(hex 32)
  id=$(hex 8)
  HR_TOKEN=$token HR_ID=$id docker create --name "$name" -p "$PORT" -e HR_TOKEN -e HR_ID "$HUMAN_REVIEW_IMAGE" >/dev/null
  docker cp "$tmp/review.diff" "$name:/review.diff" >&2
  docker start "$name" >/dev/null
  port=$(host_port "$name") || fail "$name" "the review container published no port"

  # Any HTTP answer counts; docker's port forwarder accepts connections before the proxy listens.
  deadline=$((SECONDS + 30))
  until curl -s -o /dev/null --noproxy '*' --max-time 2 "http://127.0.0.1:$port/"; do
    [[ $(running "$name") == true ]] || fail "$name" "the review container exited"
    ((SECONDS < deadline)) || fail "$name" "the review container did not answer within 30 s"
    sleep 0.5
  done
  print_access "$id" "$port" "$token"
}

wait_review() {
  local name=$1 status line

  status=$(docker wait "$name")
  line=$(docker logs "$name" 2>/dev/null)
  line=${line##*$'\n'}
  [[ $status == 0 ]] || fail "$name" "the review container exited with status $status"
  jq -e '.verdict | type == "string"' >/dev/null 2>&1 <<<"$line" || fail "$name" "the review container left no result line"
  printf '%s\n' "$line"
  docker rm "$name" >/dev/null 2>&1 || true
}

main() {
  local top name

  top=$(git rev-parse --show-toplevel)
  name=$(container_name "$top")

  case ${1:-} in
    start) start_review "$name" "$top" "${2:-HEAD}" ;;
    wait) wait_review "$name" ;;
    finish) docker stop "$name" >/dev/null ;;
    *)
      err "usage: human-review start [rev] | wait | finish"
      exit 2
      ;;
  esac
}

main "$@"
