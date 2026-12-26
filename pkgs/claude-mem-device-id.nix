# claude-mem-device-id DATA_DIR: write a new device id for the sync when settings.json has none or the database is missing.
{ writeShellApplication, coreutils, jq }:
writeShellApplication {
  name = "claude-mem-device-id";
  runtimeInputs = [ coreutils jq ];
  text = ''
    settings=$1/settings.json
    limit=$((16 * 1024 * 1024))
    # claude-mem reads only the env object of a file that has one.
    id='(if (.env | type) == "object" then .env else . end).CLAUDE_MEM_CLOUD_SYNC_DEVICE_ID'

    refuse() {
      printf '%s\n' "claude-mem-device-id: $settings $1" >&2
      exit 1
    }

    umask 077
    mkdir -p -- "$1"
    # The jail can write the data directory, so the work files lie outside it.
    work=$(mktemp -d -p "$HOME")
    trap 'rm -rf -- "$work"' EXIT

    if [[ -L $settings || -e $settings ]]; then
      [[ -f $settings && ! -L $settings ]] || refuse "is not a regular file"
      # The jail can swap the file after that test, so dd follows no symlink, waits for no fifo and stops one byte past the limit.
      dd if="$settings" of="$work/current" iflag=nofollow,nonblock,count_bytes bs=64K count="$((limit + 1))" status=none
      (($(stat -c %s -- "$work/current") <= limit)) || refuse "is larger than 16 MiB"
      jq -es 'map(type) == ["object"]' "$work/current" >/dev/null 2>&1 || refuse "does not hold exactly one JSON object"
    else
      echo '{}' >"$work/current"
    fi

    # stat does not follow a symlink, so a planted one counts as the database.
    if stat -- "$1/claude-mem.db" >/dev/null 2>&1 && jq -e "$id | strings != \"\"" "$work/current" >/dev/null; then
      exit
    fi

    jq --arg new "$(</proc/sys/kernel/random/uuid)" "$id = \$new" "$work/current" >"$work/new"
    sync -- "$work/new"
    mv -fT -- "$work/new" "$settings"
  '';
}
