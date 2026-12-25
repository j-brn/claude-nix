//! The raw mode and size of a terminal.

use std::os::fd::{AsRawFd, BorrowedFd};

use nix::sys::termios::{InputFlags, LocalFlags, SpecialCharacterIndices, Termios};

pub(super) fn raw_mode(saved: &Termios) -> Termios {
    let mut mode = saved.clone();

    mode.local_flags &=
        !(LocalFlags::ICANON | LocalFlags::ECHO | LocalFlags::ISIG | LocalFlags::IEXTEN);
    mode.input_flags &= !(InputFlags::IXON
        | InputFlags::ICRNL
        | InputFlags::INLCR
        | InputFlags::IGNCR
        | InputFlags::ISTRIP);
    mode.control_chars[SpecialCharacterIndices::VMIN as usize] = 1;
    mode.control_chars[SpecialCharacterIndices::VTIME as usize] = 0;

    mode
}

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
