//! Names in the runtime directory that the host prompts and claude-jail share.

/// The directory of the host prompts' state, below the runtime directory.
pub const DIR: &str = "claude-prompt";

/// What follows a session's unit in the name of the file that says its unlock screen was denied.
pub const UNLOCK_DENIED: &str = ".unlock-denied";
