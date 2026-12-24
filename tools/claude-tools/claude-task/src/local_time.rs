//! The local calendar time of a Unix time.

use std::mem;

use nix::libc;

/// The local calendar time of the Unix time `secs`.
pub(crate) fn local(secs: u64) -> Result<libc::tm, String> {
    let secs = libc::time_t::try_from(secs).map_err(|_| "the clock is out of range")?;
    // SAFETY: tm is plain data, for which all zeroes is a valid value.
    let mut tm: libc::tm = unsafe { mem::zeroed() };

    // SAFETY: localtime_r writes only into `tm`, which outlives the call as `secs` does. Neither
    // `start` nor `--list` sets an environment variable, so TZ does not change during it.
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return Err("the local time is unknown".into());
    }

    Ok(tm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_gives_the_calendar_time_or_an_error() {
        // 2025-12-11 10:30:30 UTC; current time zones keep the seconds and are within a day.
        let tm = local(1_765_449_030).unwrap();

        assert_eq!((tm.tm_year, tm.tm_mon, tm.tm_sec), (125, 11, 30));
        assert!((10..=12).contains(&tm.tm_mday), "{}", tm.tm_mday);
        assert_eq!(
            local(u64::MAX).err().as_deref(),
            Some("the clock is out of range")
        );
        assert_eq!(
            local(i64::MAX as u64).err().as_deref(),
            Some("the local time is unknown")
        );
    }
}
