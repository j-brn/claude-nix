//! The masked input of the password: bytes in, state out.

use std::str;
use std::time::Instant;

use zeroize::{Zeroize, Zeroizing};

use super::input::{EscKey, SETTLE};

const LIMIT: usize = 1024;
const ESC: u8 = 0x1b;
const PASTE_START: &[u8] = b"200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const TOO_LONG: &str = "The password is too long.";
const NOT_UTF8: &str = "The password is not valid UTF-8.";
const BAD_PASTE: &str = "The paste was dropped: it has a control character.";
const LONG_PASTE: &str = "The paste was dropped: it is too long.";

#[derive(Clone, Copy)]
enum State {
    Typed,
    Escape,
    // `matched` bytes of PASTE_START, or `None` once another sequence came.
    Sequence {
        matched: Option<usize>,
    },
    // The one byte that ends `ESC O`.
    Last,
    // From `start` on in the input, with `matched` bytes of PASTE_END seen.
    Paste {
        start: usize,
        matched: usize,
        refused: Option<&'static str>,
    },
}

/// The password as far as it was typed. It is kept in one buffer that never moves and is wiped
/// wherever it is not in use any more, and has no `Debug`.
pub(super) struct Field {
    input: Box<Zeroizing<[u8; LIMIT]>>,
    len: usize,
    // Whether typed bytes did not fit, so that the input is only the start of the password.
    cut: bool,
    state: State,
    esc: EscKey,
    last_read: Instant,
    message: &'static str,
}

impl Field {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            input: Box::new(Zeroizing::new([0; LIMIT])),
            len: 0,
            cut: false,
            state: State::Typed,
            esc: EscKey::default(),
            last_read: now,
            message: "",
        }
    }

    /// Takes what one read returned. Whether Enter was typed on a password that can be used; what
    /// follows it in the same read is dropped.
    pub(super) fn feed(&mut self, read: &[u8], now: Instant) -> bool {
        self.message = "";
        self.last_read = now;
        self.esc.feed(read, now);

        for &byte in read {
            if self.take(byte) {
                return self.is_ready();
            }
        }

        false
    }

    /// Whether the Esc key was typed, which only a quiet moment after its byte shows. `idle` says
    /// that the last wait for input ended without any.
    pub(super) fn tick(&mut self, now: Instant, idle: bool) -> bool {
        let settled = now.saturating_duration_since(self.last_read) >= SETTLE;

        if idle && settled && !matches!(self.state, State::Paste { .. }) {
            self.state = State::Typed;
        }

        self.esc.tick(now, idle)
    }

    /// Whether [`Field::tick`] has to look again after a short wait.
    pub(super) fn is_settling(&self) -> bool {
        self.esc.is_settling()
            || matches!(
                self.state,
                State::Escape | State::Sequence { .. } | State::Last
            )
    }

    pub(super) fn password(&self) -> &[u8] {
        &self.input[..self.len]
    }

    /// How many characters were typed.
    pub(super) fn count(&self) -> usize {
        self.password().iter().filter(|&&b| !continues(b)).count()
    }

    /// What is wrong with the last input, or an empty text.
    pub(super) fn message(&self) -> &'static str {
        self.message
    }

    pub(super) fn clear(&mut self) {
        self.truncate(0);
        self.cut = false;
    }

    fn take(&mut self, byte: u8) -> bool {
        self.state = match self.state {
            State::Typed => match byte {
                ESC => State::Escape,
                b'\r' | b'\n' => return true,
                _ => {
                    self.edit(byte);
                    State::Typed
                }
            },
            State::Escape => match byte {
                ESC => State::Escape,
                b'[' => State::Sequence { matched: Some(0) },
                b'O' => State::Last,
                _ => State::Typed,
            },
            State::Sequence { matched } => self.sequence(byte, matched),
            State::Last => State::Typed,
            State::Paste {
                start,
                matched,
                refused,
            } => self.paste(byte, start, matched, refused),
        };

        false
    }

    fn sequence(&self, byte: u8, matched: Option<usize>) -> State {
        let matched = matched
            .filter(|&i| PASTE_START[i] == byte)
            .map(|matched| matched + 1);

        match byte {
            ESC => State::Escape,
            _ if matched == Some(PASTE_START.len()) => State::Paste {
                start: self.len,
                matched: 0,
                refused: None,
            },
            b' '..=b'?' => State::Sequence { matched },
            _ => State::Typed,
        }
    }

    fn paste(
        &mut self,
        byte: u8,
        start: usize,
        matched: usize,
        mut refused: Option<&'static str>,
    ) -> State {
        let mut matching = 0;

        if byte == PASTE_END[matched] {
            matching = matched + 1;

            if matching == PASTE_END.len() {
                if let Some(refused) = refused {
                    self.truncate(start);
                    self.message = refused;
                }

                return State::Typed;
            }
        } else if matched > 0 {
            refused = Some(BAD_PASTE);
            matching = usize::from(byte == ESC);
        } else if !matches!(byte, b'\r' | b'\n') && refused.is_none() {
            if byte < b' ' || byte == 0x7f {
                refused = Some(BAD_PASTE);
            } else if !self.push(byte) {
                refused = Some(LONG_PASTE);
            }
        }

        State::Paste {
            start,
            matched: matching,
            refused,
        }
    }

    fn edit(&mut self, byte: u8) {
        match byte {
            0x08 | 0x7f => {
                let kept = self.password().iter().rposition(|&b| !continues(b));

                self.truncate(kept.unwrap_or(0));
                self.cut = false;
            }
            // Ctrl-U
            0x15 => self.clear(),
            0..b' ' => {}
            _ => {
                if !self.push(byte) {
                    self.cut = true;
                    self.message = TOO_LONG;
                }
            }
        }
    }

    fn push(&mut self, byte: u8) -> bool {
        let Some(free) = self.input.get_mut(self.len) else {
            return false;
        };

        *free = byte;
        self.len += 1;

        true
    }

    fn truncate(&mut self, len: usize) {
        self.input[len..self.len].zeroize();
        self.len = len;
    }

    // Empty stdin would only ask the unlock program whether the vault is open.
    fn is_ready(&mut self) -> bool {
        if self.cut {
            self.message = TOO_LONG;
            return false;
        }

        if str::from_utf8(self.password()).is_err() {
            self.clear();
            self.message = NOT_UTF8;
        }

        self.len > 0
    }
}

// Whether `byte` is one of a UTF-8 character's later bytes.
fn continues(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    // The field after `reads`, and whether the last one submitted.
    fn typed(reads: &[&[u8]]) -> (Field, bool) {
        let mut field = Field::new(Instant::now());
        let mut submitted = false;

        for read in reads {
            submitted = field.feed(read, Instant::now());
        }

        (field, submitted)
    }

    fn wiped(field: &Field) -> bool {
        field.input[field.len..].iter().all(|&b| b == 0)
    }

    #[test]
    fn typing_edits_the_input() {
        for (reads, password, count) in [
            (&[&b"abc"[..]][..], "abc", 3),
            (&[b"a b~"], "a b~", 4),
            (&["pä€😀".as_bytes()], "pä€😀", 4),
            (&[b"\xc3", b"\xa4"], "ä", 1),
            (&[b"ab\x7f"], "a", 1),
            (&[b"ab\x08"], "a", 1),
            (&["aä\x7f".as_bytes()], "a", 1),
            (&["a😀\x7f\x7f\x7fb".as_bytes()], "b", 1),
            (&[b"abc\x15d"], "d", 1),
            (&[b"a\tb\x00\x01\x03\x04\x1a\x1cc"], "abc", 3),
        ] {
            let (field, submitted) = typed(reads);

            assert_eq!(field.password(), password.as_bytes(), "{reads:?}");
            assert_eq!((field.count(), submitted), (count, false), "{reads:?}");
            assert!(wiped(&field), "{reads:?}");
        }
    }

    #[test]
    fn escape_sequences_are_no_input_however_they_are_split() {
        for sequence in [
            &b"\x1b[A"[..],
            b"\x1b[1;5C",
            b"\x1b[3~",
            b"\x1b[200;1~",
            b"\x1b[20~",
            b"\x1b[I",
            b"\x1b[O",
            b"\x1bOA",
            b"\x1bx",
            b"\x1b\x1b[A",
            b"\x1b\r",
        ] {
            for split in 1..=sequence.len() {
                let (first, second) = sequence.split_at(split);
                let (mut field, submitted) = typed(&[b"a", first, second, b"b"]);

                assert_eq!(field.password(), b"ab", "{sequence:?} at {split}");
                assert!(!submitted);
                assert!(!field.tick(Instant::now() + SETTLE, true));
            }
        }
    }

    #[test]
    fn only_a_byte_of_its_own_that_stays_alone_is_the_esc_key() {
        let t = Instant::now();
        let early = t + SETTLE - Duration::from_millis(1);

        for (reads, esc) in [
            (&[&b"\x1b"[..]][..], true),
            (&[b"abc", b"\x1b"], true),
            (&[b"\x1b[200~ab", b"\x1b"], true),
            (&[b"abc\x1b"], false),
            (&[b"\x1b", b"\x1b"], false),
            (&[b"\x1b\x1b"], false),
            (&[b"\x1b", b"[A"], false),
            (&[b"\x1b", b"x"], false),
            (&[b"abc"], false),
        ] {
            let mut field = Field::new(t);

            for read in reads {
                field.feed(read, t);
            }

            assert!(!field.tick(early, true), "{reads:?}");
            assert!(!field.tick(t + SETTLE, false), "{reads:?}");
            assert_eq!(field.tick(t + SETTLE, true), esc, "{reads:?}");
        }
    }

    #[test]
    fn what_follows_an_unfinished_sequence_after_a_moment_is_input() {
        let t = Instant::now();

        for start in [&b"x\x1b"[..], b"\x1b[", b"\x1bO"] {
            let mut field = Field::new(t);

            field.feed(start, t);
            assert!(field.is_settling() && !field.tick(t + SETTLE, true));
            field.feed(b"y", t + SETTLE);
            assert!(field.password().ends_with(b"y"), "{start:?}");
        }
    }

    #[test]
    fn enter_submits_what_can_be_a_password() {
        for enter in [&b"\r"[..], b"\n", b"\rmore\r"] {
            let (field, submitted) = typed(&[b"abc", enter]);

            assert!(submitted);
            assert_eq!(field.password(), b"abc");
        }

        assert!(!typed(&[b"\r"]).1);
        assert!(!typed(&[b"a\x7f\r"]).1);

        for bad in [&b"ab\xff\r"[..], b"\xc3\r", b"\xa4\r"] {
            let (field, submitted) = typed(&[bad]);

            assert!(!submitted && field.password().is_empty() && wiped(&field));
            assert_eq!(field.message(), NOT_UTF8);
        }
    }

    #[test]
    fn a_paste_is_appended_however_it_is_split() {
        let paste = "\x1b[200~pä\r\nss\n\x1b[201~".as_bytes();

        for split in 1..=paste.len() {
            let (first, second) = paste.split_at(split);
            let (mut field, submitted) = typed(&[b"a", first, second]);

            assert!(!submitted, "at {split}");
            assert_eq!(field.password(), "apäss".as_bytes(), "at {split}");
            assert_eq!(field.message(), "");
            assert!(field.feed(b"\r", Instant::now()));
        }
    }

    #[test]
    fn a_paste_with_a_control_character_is_dropped_whole() {
        for bad in [
            &b"\t"[..],
            b"\x03",
            b"\x7f",
            b"\x15",
            b"\x1b",
            b"\x1b[A",
            b"\x1b\x1b",
            b"\x1b[200~",
        ] {
            let paste = [b"\x1b[200~se", bad, b"cret\x1b[201~"].concat();

            for split in 1..=paste.len() {
                let (first, second) = paste.split_at(split);
                let (mut field, _) = typed(&[b"ab", first, second]);

                assert_eq!(field.password(), b"ab", "{bad:?} at {split}");
                assert!(wiped(&field));
                assert!(split == paste.len() || field.message() == BAD_PASTE);
                field.feed(b"c", Instant::now());
                assert_eq!((field.password(), field.message()), (&b"abc"[..], ""));
            }
        }
    }

    #[test]
    fn the_input_ends_at_its_limit() {
        let full = [b'x'; LIMIT];
        let (mut field, _) = typed(&[&full]);

        assert_eq!((field.count(), field.message()), (LIMIT, ""));
        field.feed(b"y", Instant::now());
        assert_eq!((field.password(), field.message()), (&full[..], TOO_LONG));

        // Not the start of a longer password.
        for _ in 0..2 {
            assert!(!field.feed(b"\r", Instant::now()));
            assert_eq!((field.count(), field.message()), (LIMIT, TOO_LONG));
        }

        field.feed(b"\x7f", Instant::now());
        assert!(field.feed(b"\r", Instant::now()));
        assert_eq!(field.password(), &full[1..]);
        field.feed(b"yy", Instant::now());
        field.feed(b"\x15z", Instant::now());
        assert!(field.feed(b"\r", Instant::now()));
        field.clear();
        assert!(field.password().is_empty() && wiped(&field));

        let (field, _) = typed(&[b"ab\x1b[200~", &full, b"\x1b[201~"]);

        assert_eq!(
            (field.password(), field.message()),
            (&b"ab"[..], LONG_PASTE)
        );
        assert!(wiped(&field));
    }
}
