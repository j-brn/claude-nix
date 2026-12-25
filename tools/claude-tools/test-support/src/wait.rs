//! Waiting for a condition, and conditions read from `/proc`.

use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, thread};

/// Seconds for a wait that only a hang should reach, so a busy machine does not fail a test.
pub const WAIT: u64 = 120;

/// Polls `condition` every 50 ms and returns whether it held within `seconds`.
pub fn wait_until(mut condition: impl FnMut() -> bool, seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);

    while !condition() {
        if Instant::now() > deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }

    true
}

/// Whether a unix socket bound at `sock` is listening, as `/proc/net/unix` shows it.
pub fn listening(sock: &Path) -> bool {
    // A probing connection would show in the server's log and count.
    let table = fs::read_to_string("/proc/net/unix").unwrap_or_default();

    table.lines().any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let flags = fields
            .get(3)
            .and_then(|hex| u32::from_str_radix(hex, 16).ok());

        // 0x10000 is the kernel's __SO_ACCEPTCON.
        flags.is_some_and(|flags| flags & 0x10000 != 0)
            && fields.last().is_some_and(|path| Path::new(path) == sock)
    })
}
