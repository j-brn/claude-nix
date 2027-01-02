//! The raw mode of a terminal.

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
