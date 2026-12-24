//! The limits on output and time that both ways of asking keep.

use std::time::Instant;

pub(crate) const OUTPUT_LIMIT: usize = 4096;

pub(crate) fn seconds_left(deadline: Instant) -> u32 {
    let left = deadline
        .saturating_duration_since(Instant::now())
        .as_millis();

    // At least 1, since zenity reads --timeout=0 as no timeout.
    u32::try_from((left + 500) / 1000).map_or(u32::MAX, |left| left.max(1))
}
