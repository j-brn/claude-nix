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
    /// it until too little time was left, or its requester left before an answer.
    Refused,
    /// No terminal was attached to show the question until too little time was left, or its
    /// terminal had left when it timed out, so the user has not decided anything.
    NoTerminal,
}
