# Prints the usage reports the gateway leaves for the jails, with a warning above one older than 15 minutes.
# Arguments of show: the file in the report directory, the option under claude.gateway that turns it on, and a hint for when it is missing.
show() {
  local file=$HOME/.local/state/claude-gateway/report/$1
  local age

  # The gateway can write the report directory, and a symlink there could name a file only the jail can read.
  if [[ -L ${file%/*} || -L $file || ! -f $file ]]; then
    printf '%s\n' "There is no $1: claude.gateway.$2.enable is off, or the file has not been written yet.${3:-}"
    return
  fi

  age=$((EPOCHSECONDS - $(stat -c %Y -- "$file")))
  ((age <= 900)) || printf '%s\n' "Warning: $1 is $((age / 60)) minutes old."
  cat -- "$file"
}

show limits.txt watch " On the host, claude-gateway usage prints the limits."
echo
show stats/stats.txt stats
