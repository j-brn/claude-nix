use std::os::fd::{AsRawFd, BorrowedFd};

/// The columns and rows of `tty`, both 0 when it is no terminal.
pub fn window_size(tty: BorrowedFd) -> (u16, u16) {
    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };

    // SAFETY: TIOCGWINSZ writes one winsize into the struct it is given.
    if unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCGWINSZ, &mut size) } != 0 {
        return (0, 0);
    }

    (size.ws_col, size.ws_row)
}
