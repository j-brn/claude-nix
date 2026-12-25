//! The answer to a prompt.

/// The user's answer to a [`Prompt`](crate::Prompt).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The user confirmed.
    Allowed,
    /// The user clicked the button an `--extra-button` option added.
    Extra,
    /// The user said no, a question that was on screen ran out of time or broke off, or a dialog
    /// could not be shown.
    Denied,
    /// Another question of this prompt was still open, questions for the same tmux pane held
    /// it until too little time was left, or its requester left before an answer.
    Refused,
    /// The question ran out of time without a terminal it could be answered on: none was attached
    /// in time, tmux did not tell whether another prompt could cover it there, or the terminal that
    /// showed it had left. The user has not decided anything.
    NoTerminal,
}
