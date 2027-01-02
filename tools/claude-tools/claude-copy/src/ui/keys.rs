//! The keys of the popup, decoded from what the terminal sends.

const ESC: u8 = 0x1b;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Close,
    Other,
}

/// Input that is not decoded yet.
#[derive(Default)]
pub(super) struct Keys(Vec<u8>);

impl Keys {
    pub(super) fn feed(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    /// The next whole key.
    pub(super) fn next(&mut self) -> Option<Key> {
        let (key, length) = decode(&self.0)?;

        self.0.drain(..length);

        Some(key)
    }

    /// Whether the input ends in what may be the start of a longer sequence.
    pub(super) fn is_partial(&self) -> bool {
        !self.0.is_empty()
    }

    /// Ends a partial sequence after which nothing came: the Esc key if it is only that.
    pub(super) fn settle(&mut self) -> Option<Key> {
        let escape = self.0 == [ESC];

        self.0.clear();

        escape.then_some(Key::Close)
    }
}

// The first key of `input` and its length, or `None` while it is not complete.
fn decode(input: &[u8]) -> Option<(Key, usize)> {
    Some(match input {
        [] | [ESC] | [ESC, b'O'] => return None,
        [ESC, ESC, ..] => (Key::Close, 1),
        [ESC, b'[', rest @ ..] => {
            let end = rest.iter().position(|b| !(b' '..=b'?').contains(b))?;
            let key = match &rest[..=end] {
                b"A" => Key::Up,
                b"B" => Key::Down,
                b"5~" => Key::PageUp,
                b"6~" => Key::PageDown,
                b"15~" => Key::Close,
                _ => Key::Other,
            };

            (key, end + 3)
        }
        [ESC, b'O', b'A', ..] => (Key::Up, 3),
        [ESC, b'O', b'B', ..] => (Key::Down, 3),
        [ESC, b'O', ..] => (Key::Other, 3),
        [ESC, ..] => (Key::Other, 2),
        [b'k', ..] => (Key::Up, 1),
        [b'j', ..] => (Key::Down, 1),
        [b'\r' | b'\n', ..] => (Key::Enter, 1),
        [b'q', ..] => (Key::Close, 1),
        _ => (Key::Other, 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(chunks: &[&[u8]]) -> Vec<Key> {
        let mut input = Keys::default();
        let mut keys = Vec::new();

        for chunk in chunks {
            input.feed(chunk);

            while let Some(key) = input.next() {
                keys.push(key);
            }
        }

        keys.extend(input.settle());
        assert!(!input.is_partial());

        keys
    }

    #[test]
    fn keys_are_decoded() {
        for (bytes, key) in [
            (&b"\x1b[A"[..], Key::Up),
            (b"\x1bOA", Key::Up),
            (b"k", Key::Up),
            (b"\x1b[B", Key::Down),
            (b"\x1bOB", Key::Down),
            (b"j", Key::Down),
            (b"\x1b[5~", Key::PageUp),
            (b"\x1b[6~", Key::PageDown),
            (b"\r", Key::Enter),
            (b"\n", Key::Enter),
            (b"q", Key::Close),
            (b"\x1b[15~", Key::Close),
            (b"\x1b", Key::Close),
            (b"\x1b[1;5A", Key::Other),
            (b"\x1bOP", Key::Other),
            (b"\x1bq", Key::Other),
            (b"\x1b[<0;1;1M", Key::Other),
            (b"x", Key::Other),
        ] {
            assert_eq!(keys(&[bytes]), [key], "{bytes:?}");
        }
    }

    #[test]
    fn a_sequence_in_parts_is_one_key_and_a_cut_one_is_none() {
        assert_eq!(
            keys(&[b"\x1b", b"[", b"1", b"5~", b"j"]),
            [Key::Close, Key::Down]
        );
        assert_eq!(keys(&[b"\x1b["]), []);
        assert_eq!(keys(&[b"\x1bO"]), []);
        assert_eq!(keys(&[b"\x1b\x1b"]), [Key::Close, Key::Close]);
        assert_eq!(
            keys(&[b"jj\x1b[A\r"]),
            [Key::Down, Key::Down, Key::Up, Key::Enter]
        );
    }
}
