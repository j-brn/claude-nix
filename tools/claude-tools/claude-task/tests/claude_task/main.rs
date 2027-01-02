//! Black-box checks of the launcher and its client: each test starts its own
//! launcher with fake zenity, tmux and systemctl in a fresh directory and talks
//! to it over the socket. The checks of `start`, `child` and `attach` run them
//! with a fake `claude` launcher and systemd-cat and a fresh `HOME`.

mod attach;
mod attach_jobs;
mod attach_list;
mod attach_terminal;
mod checks;
mod child;
mod clear;
mod discovery;
mod fixture;
mod grant;
mod launch;
mod launch_beside_job;
mod line;
mod list;
mod name;
mod nudge;
mod panel;
mod prompt;
mod session;
mod start;
mod start_name;
mod start_terminal;
mod status;
mod strip;
mod trust;
mod view;
