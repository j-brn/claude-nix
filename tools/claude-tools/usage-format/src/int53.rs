use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::invalid::Invalid;

/// A count, an amount in millionths of a dollar or a time in seconds since the epoch: an
/// integer from 0 to 2^53, which every JSON reader holds exactly.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(try_from = "u64")]
pub struct Int53(u64);

impl Int53 {
    /// The value 1.
    pub const ONE: Self = Self(1);
    /// The largest value, 2^53.
    pub const MAX: Self = Self(1 << 53);

    /// The sum, or [`Int53::MAX`] when it is larger.
    pub fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0)).min(Self::MAX)
    }
}

impl TryFrom<u64> for Int53 {
    type Error = Invalid;

    fn try_from(value: u64) -> Result<Self, Invalid> {
        (value <= Self::MAX.0)
            .then_some(Self(value))
            .ok_or(Invalid::Number)
    }
}

impl From<Int53> for u64 {
    fn from(value: Int53) -> Self {
        value.0
    }
}

/// The whole seconds since the epoch, 0 for a time before it.
impl From<SystemTime> for Int53 {
    fn from(time: SystemTime) -> Self {
        let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();

        Self(since.as_secs()).min(Self::MAX)
    }
}

impl fmt::Display for Int53 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
