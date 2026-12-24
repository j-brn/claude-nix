//! The answer to a prompt.

/// The user's answer to a [`Prompt`](crate::Prompt).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The user confirmed.
    Allowed,
    /// The user clicked the button an `--extra-button` option added.
    Extra,
    /// The user said no, the prompt timed out or broke off, or nothing could show it.
    Denied,
    /// Another question of this prompt was still open, questions for the same tmux pane held
    /// it until too little time was left, its requester left while it waited, or the wait
    /// failed, so this one was never shown.
    Refused,
}
