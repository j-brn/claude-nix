use std::time::Duration;

use nix::time::{ClockId, clock_gettime};

/// The time since boot, suspended time included.
pub fn boottime() -> Duration {
    clock_gettime(ClockId::CLOCK_BOOTTIME)
        .expect("CLOCK_BOOTTIME exists on Linux")
        .into()
}
