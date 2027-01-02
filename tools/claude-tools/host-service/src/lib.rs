//! What the host services of the claude-tools share: sockets, child processes, the reply format,
//! text checks, the boot clock, the private tmux session, paths a jail can swap, arguments, jobs,
//! prompt files, task names, the size of a terminal and the modes of an approval ahead.

mod arguments;
mod ascii;
mod clock;
mod frame;
mod grant;
mod held_path;
mod process;
mod socket;
mod tmux;
mod window;

pub mod job;
pub mod prompt;
pub mod task;

pub use arguments::absolute;
pub use ascii::{is_uuid, json_string, printable, wrap_words};
pub use clock::boottime;
pub use frame::{DECLINED, EXIT, NOT_RUN, PUSH_GRANT, STDERR, STDOUT};
pub use grant::{GRANT_MINUTES, GrantMode};
pub use held_path::{is_repository, open_held, open_regular};
pub use process::{
    LD_COPY_PREFIX, close_inherited, drop_ld, set_aside_ld, wait, wait_fed, without_ld,
};
pub use socket::{Server, accept, gone, listen, remove_socket, shutdown_signals, spawn};
pub use tmux::{
    CLAUDE_NAME, CLAUDE_PANE, TMUX_ENV, launch_dir, private_dir, private_tmux, prompt_mode,
    session_name, tmux_word, wraps,
};
pub use window::window_size;
