//! Text that is safe to show on a terminal or in a prompt.

use std::fmt::Write;

/// Whether `text` holds only printable ASCII, space included.
pub fn printable(text: &[u8]) -> bool {
    text.iter().all(|b| (b' '..=b'~').contains(b))
}

/// `text` in rows of at most `width` characters, broken at spaces and inside a word only when it
/// is wider than a row.
pub fn wrap_words(text: &str, width: usize) -> String {
    let mut rows: Vec<Vec<char>> = Vec::new();

    for word in text.split(' ') {
        let word: Vec<char> = word.chars().collect();

        match rows.last_mut() {
            Some(row) if row.len() + 1 + word.len() <= width => {
                row.push(' ');
                row.extend(word);
            }
            _ => rows.extend(word.chunks(width).map(<[char]>::to_vec)),
        }
    }

    rows.iter()
        .map(String::from_iter)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `text` as a JSON string with everything outside printable ASCII escaped, so a
/// log line stays one line of plain text.
pub fn json_string(text: &str) -> String {
    let mut out = String::from("\"");

    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }

    out.push('"');

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_string_escapes_like_python_json_dumps() {
        assert_eq!(json_string("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(json_string("\u{1b}\n\t\u{7f}"), r#""\u001b\n\t\u007f""#);
        assert_eq!(
            json_string("\u{430}\u{202e}\u{1f600}"),
            r#""\u0430\u202e\ud83d\ude00""#
        );
    }
}
