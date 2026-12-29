//! A prompt asked on the tmux client of the session's terminal.

mod display;
mod field;
#[cfg(test)]
mod fixture;
mod input;
mod paint;
mod program;
mod render;
mod session;
mod shown;
mod text;
mod tty;
mod unlock_frames;
mod unlock_screen;
mod wire;

pub(crate) use display::Terminal;
pub use program::prompt_subcommand;
pub use render::MARK;
pub(crate) use session::Asked;
pub use tty::window_size;
pub(crate) use wire::{DENY, STARTED, UNLOCK, UNLOCKED, option};
