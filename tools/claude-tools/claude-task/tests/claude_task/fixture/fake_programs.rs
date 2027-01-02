//! The fake tmux and systemctl scripts and the tmux calls they log or should get.

use std::fs;
use std::path::Path;

use crate::fixture::{CHILD_BINARY, CHILD_TMUX_CONF};

// The strip thread runs beside requests, so its commands are logged apart from the others.
pub(crate) const FAKE_TMUX: &str = r#"#!@bash@
[[ -z ${LD_LIBRARY_PATH+set} ]] || printf '%s\n' "$0 $*" >> '@base@/ld.log'
if [[ $1 == wait-for ]]; then
  printf '%s\0' "$@" >> '@base@/wait-calls'
  printf '\n' >> '@base@/wait-calls'
  # Without the signals directory the server is gone, and tmux refuses the wait at once.
  until rmdir '@base@/signals/draw' 2> /dev/null; do [[ -d '@base@/signals' ]] || exit 1; sleep 0.05; done
  exit 0
fi
log=tmux-calls
if [[ $1 == set-option ]]; then log=strip-calls
elif [[ $1 == list-panes || $3 == list-clients ]]; then log=view-calls
elif [[ $3 == has-session || $3 == capture-pane || $7 == *@claude-pane* ]]; then log=session-calls; fi
printf '%s\0' "$@" >> "@base@/$log"
printf '\n' >> "@base@/$log"
if [[ $4 == @task ]]; then touch '@base@/task-set'; fi
if [[ $log == strip-calls ]]; then exit 0; fi
if [[ $1 == -S && -e "@base@/fail.$3" ]]; then exit 1; fi
# A test puts what happens in a child during a call into `on.<command>`.
if [[ $1 == -S && -e "@base@/on.$3" ]]; then source "@base@/on.$3"; fi
# Claude's pane in a session has the session's name as its id.
if [[ $7 == *@claude-pane* ]]; then s=${6#=}; echo "%${s%:}"; exit 0; fi
# A child's pane shows the file `screen.<session>`; a paste turns `pasted.<session>` into it.
if [[ $3 == capture-pane ]]; then cat "@base@/screen.${6#%}" 2> /dev/null; exit 0; fi
if [[ $3 == display-message && -e '@base@/fail.pane_in_mode' ]]; then exit 1; fi
if [[ $3 == display-message ]]; then [[ -e "@base@/copy-mode.${6#%}" ]] && echo 1 || echo 0; exit 0; fi
if [[ $3 == paste-buffer ]]; then
  s=${9#%}
  [[ ! -e "@base@/pasted.$s" ]] || mv "@base@/pasted.$s" "@base@/screen.$s"
  exit 0
fi
if [[ $3 == set-buffer || $3 == delete-buffer || $3 == send-keys ]]; then exit 0; fi
if [[ $1 == display-message ]]; then exec cat '@base@/display'; fi
if [[ $1 == split-window ]]; then
  if [[ -e '@base@/task-set' ]]; then echo yes; else echo no; fi > '@base@/split-task-set'
  exit 0
fi
if [[ $1 == list-panes ]]; then exec cat '@base@/panes'; fi
if [[ $3 == list-clients ]]; then exec cat '@base@/clients'; fi
if [[ $3 == has-session ]]; then [[ $5 == =* && -e "@base@/live.${5#=}" ]]; exit; fi
if [[ $4 == list-sessions && -e "$3.hang" ]]; then exec sleep 30; fi
if [[ $4 == list-sessions && -e "$3.gone" ]]; then exit 1; fi
if [[ $4 == list-sessions && -e "$3.sessions" ]]; then exec cat "$3.sessions"; fi
if [[ $3 == attach || $4 == attach ]]; then printf '%s\n' "${TMUX-unset}" > '@base@/attach-tmux'; printf '%s\n' "${CLAUDE_COPY_TMUX-unset}" > '@base@/attach-copy-tmux'; [[ ! -e '@base@/attach-fail' ]]; exit $(($? * 3)); fi
printf '%s\n' "${CLAUDE_JAIL_TMUX-unset}" >> '@base@/tmux-marker'
if [[ $1 == list-clients ]]; then [[ -e '@base@/no-client' ]]; exit; fi
while [[ $# -gt 0 && $1 != -s ]]; do shift; done
slug=$2
pwd > "@base@/cwd.$slug"
if [[ -e "@base@/units.$slug" ]]; then
  if [[ -s '@base@/units' ]]; then printf '\n' >> '@base@/units'; fi
  printf '%s\n' "$(< "@base@/units.$slug")" >> '@base@/units'
fi
if [[ -e "@base@/tmux-fail.$slug" ]]; then exit 1; fi
exit 0
"#;

pub(crate) const FAKE_SYSTEMCTL: &str = r#"#!@bash@
[[ -z ${LD_LIBRARY_PATH+set} ]] || printf '%s\n' "$0 $*" >> '@base@/ld.log'
if [[ " $* " == *' ActiveState '* ]]; then
  printf '%s\n' "$*" >> '@base@/states-argv'
  if [[ -e '@base@/states-fail' ]]; then exit 1; fi
  if [[ -e '@base@/states-hang' ]]; then exec sleep 30; fi
  for unit; do
    [[ $unit == claude-job-* ]] || continue
    state=(inactive dead 0 0)
    if [[ -e "@base@/$unit" ]]; then read -ra state < "@base@/$unit"; fi
    printf 'ExecMainCode=%s\nExecMainStatus=%s\nId=%s\nActiveState=%s\nSubState=%s\nExecMainExitTimestamp=\n\n' \
      "${state[2]}" "${state[3]}" "$unit" "${state[0]}" "${state[1]}"
  done
  exit 0
fi
printf '%s\0' "$@" > '@base@/systemctl-argv'
if [[ -e '@base@/systemctl-fail' ]]; then exit 1; fi
if [[ -e '@base@/units' ]]; then printf '%s\n' "$(< '@base@/units')"; fi
# The units that the next call shows.
if [[ -e '@base@/units.next' ]]; then mv '@base@/units.next' '@base@/units'; fi
exit 0
"#;

pub(crate) fn tmux_calls(dir: &Path) -> Vec<Vec<String>> {
    call_log(&dir.join("tmux-calls"))
}

pub(crate) fn call_log(log: &Path) -> Vec<Vec<String>> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| {
            line.trim_end_matches('\0')
                .split('\0')
                .map(String::from)
                .collect()
        })
        .collect()
}

/// The tmux call that starts `session` from its launch record in `run`.
pub(crate) fn new_session(run: &Path, session: &str, repo: &str) -> Vec<String> {
    [
        "-S",
        &run.join("tmux.sock").display().to_string(),
        "-f",
        CHILD_TMUX_CONF,
        "new-session",
        "-d",
        "-s",
        session,
        "-x",
        "200",
        "-y",
        "50",
        "-e",
        "CLAUDE_JAIL_TMUX=1",
        "-e",
        &format!("CLAUDE_JAIL_DIR={repo}"),
        "-e",
        &format!("CLAUDE_PROMPT_DISPLAY={}", run.join("display").display()),
        "-e",
        &format!("CLAUDE_PROMPT_ORIGIN={session}"),
        "--",
        CHILD_BINARY,
        "child",
        &run.join(format!("{session}.json")).display().to_string(),
        ";",
        "set-option",
        "-F",
        "-t",
        &format!("={session}:"),
        "@claude-pane",
        "#{pane_id}",
        ";",
        "set",
        "-t",
        &format!("={session}:"),
        "prefix",
        "C-b",
        ";",
        "set-option",
        "-t",
        &format!("={session}:"),
        "mouse",
        "on",
    ]
    .map(String::from)
    .to_vec()
}
