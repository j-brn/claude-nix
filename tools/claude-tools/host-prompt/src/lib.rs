//! The host prompt for the claude-tools host services: yes/no and checklist questions, and the
//! unlock of the password vault.

mod answer;
mod limits;
mod locks;
mod phrase;
mod prompt;
mod silence;
mod terminal;
mod unlock;
mod wording;

pub use answer::{Answer, Unlocking};
pub use locks::{pane_lock, pane_wait_lock, prompt_dir, session_wait_lock};
pub use phrase::read_phrase;
pub use prompt::{Prompt, UNLOCK_TITLE};
pub use silence::{Silence, Snapshot};
pub use terminal::{MARK, prompt_subcommand};
pub use unlock::{UnlockExit, try_unlock};
pub use wording::{WRAP, name_jail, wrap};
