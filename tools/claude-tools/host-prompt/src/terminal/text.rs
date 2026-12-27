//! The rows a text takes on the screen, without the characters that would hide or reorder it.

use std::mem;

use ratatui_core::style::Style;

pub(super) fn push(
    lines: &mut Vec<(Style, String)>,
    cols: usize,
    style: Style,
    first: &str,
    rest: &str,
    text: &str,
) {
    let pieces = wrap(&clean(text), cols.saturating_sub(first.len()));

    for (i, piece) in pieces.into_iter().enumerate() {
        lines.push((
            style,
            format!("{}{piece}", if i == 0 { first } else { rest }),
        ));
    }
}

fn clean(text: &str) -> String {
    text.chars()
        // These are invisible or reorder the text around them, so the screen would not show what runs.
        .map(|c| {
            let hidden = matches!(
                c,
                '\u{ad}'
                    | '\u{61c}'
                    | '\u{115f}'
                    | '\u{1160}'
                    | '\u{180e}'
                    | '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}'
                    | '\u{3164}'
                    | '\u{fe00}'..='\u{fe0f}'
                    | '\u{feff}'
                    | '\u{ffa0}'
                    | '\u{fff9}'..='\u{fffb}'
                    | '\u{e0001}'
                    | '\u{e0020}'..='\u{e007f}'
                    | '\u{e0100}'..='\u{e01ef}'
            );

            if c.is_control() || hidden {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect()
}

pub(super) fn wrap(line: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;

    for c in line.chars() {
        let n = cells(c);

        if used + n > width {
            lines.push(mem::take(&mut current));
            used = 0;
        }

        current.push(c);
        used += n;
    }

    lines.push(current);

    lines
}

pub(super) fn cells(c: char) -> usize {
    // The layout's estimate, made without a width table; `shows` refuses rows that differ from it.
    if c.is_ascii() { 1 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_replaces_every_control_character() {
        assert_eq!(
            clean("a\x1b[2Jb\tc\u{7f}d\u{9b}e\nf"),
            "a\u{fffd}[2Jb\u{fffd}c\u{fffd}d\u{fffd}e\u{fffd}f"
        );
        assert_eq!(
            clean("a\u{202e}b\u{200b}c\u{ad}d\u{3164}e\u{e0041}f"),
            "a\u{fffd}b\u{fffd}c\u{fffd}d\u{fffd}e\u{fffd}f"
        );
        assert_eq!(
            clean("a\u{fe0f}b\u{fe00}c\u{e0100}d"),
            "a\u{fffd}b\u{fffd}c\u{fffd}d"
        );
        assert_eq!(clean("plain é 好 😀"), "plain é 好 😀");
    }

    #[test]
    fn wrap_never_exceeds_the_width() {
        assert_eq!(wrap("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(wrap("", 4), [""]);
        assert_eq!(wrap("ééé", 4), ["éé", "é"]);
        assert_eq!(wrap("aé", 2), ["a", "é"]);
        assert_eq!(wrap("a好b", 3), ["a好", "b"]);
    }
}
