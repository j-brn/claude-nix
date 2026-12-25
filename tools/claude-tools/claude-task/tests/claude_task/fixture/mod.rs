mod fake_programs;
mod home;
mod invocation;
mod jail_units;
mod jobs;
mod launcher;
mod processes;
mod requests;
mod task_files;

pub(crate) use fake_programs::{FAKE_SYSTEMCTL, FAKE_TMUX, call_log, new_session, tmux_calls};
pub(crate) use home::{Home, assert_meta_argv};
pub(crate) use invocation::{
    CHILD_BINARY, CHILD_TMUX_CONF, CLAUDE_LAUNCHER, CLAUDE_TASK, GENERATED, INHERITED_SETTINGS,
    INHERITED_TASK_ENV, PROMPT_ENV, TASK, TASK_LAUNCH, TASK_STATUS, TMUX_CONF,
};
pub(crate) use jail_units::{block, session_unit, unit};
pub(crate) use jobs::{add_job, job_unit, set_job_state};
pub(crate) use launcher::{Fixture, Launcher, discovery_with_claude_json, hold_prompt, trusted};
pub(crate) use processes::{accepts, answered, answered_while_open, on_terminal, text, wait_child};
pub(crate) use requests::{
    NOT_CONFIRMED, json, launch, launch_lines, line, name_request, no_status, reply,
};
pub(crate) use task_files::{
    DONE, changed, generated_ids, launch_record, mode, root_entries, task_vars,
};
