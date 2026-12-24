//! Helpers shared by the black-box tests of the claude-tools crates.

mod directory;
mod executable;
mod http;
mod served;
mod tmux;
mod wait;
mod zenity;

pub use directory::{short_socket_dir, tmpfs_dir, unique};
pub use executable::{bash, install_executable};
pub use http::{Client, Reply, connect, read_head};
pub use served::{Log, Served, Stderr, start_listening};
pub use tmux::Tmux;
pub use wait::{WAIT, flock_waiter, listening, wait_until};
pub use zenity::Zenity;
