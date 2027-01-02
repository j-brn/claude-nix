//! What the approvals ahead of the host services have in common.

use std::fmt::{self, Display, Formatter};
use std::ops::RangeInclusive;

use serde::Deserialize;

/// For how many minutes the user can approve something ahead.
pub const GRANT_MINUTES: RangeInclusive<u32> = 1..=1440;

/// Whether the user is there to be asked for what an approval ahead does not allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrantMode {
    /// The user is at the machine and is asked.
    Attended,
    /// The user answers no prompt, so it is refused.
    Away,
}

impl GrantMode {
    /// What happens to everything else, as the end of a prompt's text.
    pub fn rest(self) -> &'static str {
        match self {
            Self::Attended => "Everything else still asks.",
            Self::Away => "Everything else is refused until /back.",
        }
    }
}

impl Display for GrantMode {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Attended => "attended",
            Self::Away => "away",
        })
    }
}
