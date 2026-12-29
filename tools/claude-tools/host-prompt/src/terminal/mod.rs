//! A prompt asked on the tmux client of the session's terminal.

mod display;
#[cfg(test)]
mod fixture;
mod input;
mod program;
mod render;
mod session;
mod shown;
mod text;
mod tty;
mod wire;

pub(crate) use display::Terminal;
pub use program::prompt_subcommand;
pub use render::MARK;
pub(crate) use session::Asked;
pub use tty::window_size;
pub(crate) use wire::option;
