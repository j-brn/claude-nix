//! A text in rows of the screen. What is not in the text itself is in reverse video or colour,
//! which no text can contain.

use std::iter;

use crate::clean::is_plain;

/// Cells at the start of each row that say whether it starts a line.
const GUTTER: usize = 2;

/// A part of a line that fits in one row.
pub(super) struct Row<'a> {
    text: &'a str,
    is_continued: bool,
}

/// `text` in rows of at most `columns` cells. A row holds at least one character, which takes up to
/// eight cells beside the gutter.
pub(super) fn rows(text: &str, columns: usize) -> Vec<Row<'_>> {
    text.split('\n')
        .flat_map(|line| wrap(line, columns.saturating_sub(GUTTER)))
        .collect()
}

fn wrap(line: &str, width: usize) -> impl Iterator<Item = Row<'_>> {
    let mut rest = Some(line);
    let mut is_continued = false;

    iter::from_fn(move || {
        let text = rest?;
        let first = text.chars().next().map_or(0, char::len_utf8);
        let (row, after) = text.split_at(fitting(text, width).max(first));
        let row = Row {
            text: row,
            is_continued,
        };

        rest = (!after.is_empty()).then_some(after);
        is_continued = true;

        Some(row)
    })
}

// The bytes of `text` that fit in `width` cells.
fn fitting(text: &str, width: usize) -> usize {
    let mut used = 0;

    text.char_indices()
        .find(|(_, c)| {
            used += cells(*c);
            used > width
        })
        .map_or(text.len(), |(at, _)| at)
}

// The most cells `c` takes, so that no row is wider than the screen.
fn cells(c: char) -> usize {
    match c {
        ' '..='~' => 1,
        _ => mark(c).map_or(2, |mark| mark.chars().count()),
    }
}

fn mark(c: char) -> Option<String> {
    match c {
        '\t' => Some("→ ".into()),
        _ if is_plain(c) => None,
        _ => Some(format!("U+{:04X}", u32::from(c))),
    }
}

impl Row<'_> {
    /// Whether the row goes on with the line of the row before.
    pub(super) fn is_continued(&self) -> bool {
        self.is_continued
    }

    pub(super) fn paint(&self) -> String {
        let gutter = if self.is_continued {
            reversed("↪")
        } else {
            "\x1b[36m│\x1b[39m".into()
        };

        format!("{gutter} {}", paint(self.text))
    }
}

fn paint(text: &str) -> String {
    let visible = text.trim_end_matches(' ');
    let mut out = String::new();

    for c in visible.chars() {
        match mark(c) {
            Some(mark) => out.push_str(&reversed(&mark)),
            None if c.is_ascii() => out.push(c),
            // It can look like an ASCII letter.
            None => out.push_str(&format!("\x1b[35m{c}\x1b[39m")),
        }
    }

    for _ in visible.len()..text.len() {
        out.push_str(&reversed("·"));
    }

    out
}

fn reversed(mark: &str) -> String {
    format!("\x1b[7m{mark}\x1b[27m")
}

/// The first line of `text` that is not blank in one row of at most `width` cells, with a mark when
/// there is more.
pub(super) fn label(text: &str, width: usize) -> String {
    let line = text
        .split('\n')
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();

    if line == text && fitting(line, width) == line.len() {
        return paint(line);
    }

    let end = fitting(line, width.saturating_sub(1));

    format!("{}{}", paint(&line[..end]), reversed("…"))
}

#[cfg(test)]
pub(super) mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::*;
    use crate::clean::Clean;

    /// The text that painted rows show, with the gutter and the marks taken back.
    pub(in crate::ui) fn shown(rows: &[String]) -> String {
        let mut text = String::new();

        for (i, row) in rows.iter().enumerate() {
            let content = if let Some(content) = row.strip_prefix("\x1b[7m↪\x1b[27m") {
                content
            } else {
                if i > 0 {
                    text.push('\n');
                }
                row.strip_prefix("\x1b[36m│\x1b[39m")
                    .unwrap_or_else(|| panic!("no gutter in row {i}: {row:?}"))
            };
            let mut parts = content.split("\x1b[");
            let first = parts.next().unwrap_or_default();

            text.push_str(first.strip_prefix(' ').expect("a space beside the gutter"));

            let mut is_reversed = false;

            for part in parts {
                let (code, part) = part.split_once('m').expect("a style");

                match code {
                    "7" => is_reversed = true,
                    "27" => is_reversed = false,
                    "35" | "39" => {}
                    _ => panic!("no known style in row {i}: {row:?}"),
                }

                if is_reversed {
                    text.push_str(&unmarked(part));
                } else {
                    text.push_str(part);
                }
            }
        }

        text
    }

    fn unmarked(marks: &str) -> String {
        let mut text = String::new();
        let mut rest = marks;

        while !rest.is_empty() {
            let (c, after) = if let Some(after) = rest.strip_prefix("→ ") {
                ('\t', after)
            } else if let Some(after) = rest.strip_prefix('·') {
                (' ', after)
            } else {
                let code = rest.strip_prefix("U+").expect("a known mark");
                let after = code.trim_start_matches(|c: char| c.is_ascii_hexdigit());
                let code = u32::from_str_radix(&code[..code.len() - after.len()], 16).unwrap();

                (char::from_u32(code).unwrap(), after)
            };

            text.push(c);
            rest = after;
        }

        text
    }

    /// `rows` as a pane of a real tmux server holds them after they were printed.
    fn in_tmux(rows: &[String]) -> Vec<String> {
        let dir = test_support::short_socket_dir(Path::new(&test_support::unique("claude-copy")));
        let file = dir.join("rows");
        let tmux = |args: &[&str]| {
            let output = Command::new("tmux")
                .arg("-uS")
                .arg(dir.join("sock"))
                .args(["-f", "/dev/null"])
                .args(args)
                .env_remove("TMUX")
                .output()
                .unwrap();

            String::from_utf8(output.stdout).unwrap()
        };

        // tmux prints only changes of the style, and with a plain end each row begins with none.
        fs::write(&file, format!("{}|\nEND", rows.join("|\n"))).unwrap();
        tmux(&[
            "start-server",
            ";",
            "set-option",
            "-g",
            "history-limit",
            "100000",
            ";",
            "new-session",
            "-d",
            "-x",
            "80",
            &format!("cat '{}'; exec sleep 1000", file.display()),
        ]);

        let mut screen = String::new();
        let ended = test_support::wait_until(
            || {
                screen = tmux(&["capture-pane", "-p", "-e", "-S", "-"]);
                screen.trim_end().ends_with("END")
            },
            test_support::WAIT,
        );

        tmux(&["kill-server"]);
        fs::remove_dir_all(&dir).unwrap();
        assert!(ended, "{screen}");

        screen
            .replace("\x1b[0m", "\x1b[27m")
            .lines()
            .take(rows.len())
            .map(|row| row.strip_suffix('|').expect("the end of the row").into())
            .collect()
    }

    fn nasty() -> Vec<String> {
        vec![
            "".into(),
            "ls".into(),
            "\tif x:\r\n\t\ty  \r\nz\t \t".into(),
            "a  \n  \n\n   b".into(),
            "好き嫌い😀".repeat(40),
            "e\u{301}".repeat(60),
            format!("a{}|", "\u{301}".repeat(300)),
            format!("a{}b", "\u{1161}\u{102b}".repeat(50)),
            "x".repeat(5000),
            " ".repeat(300),
            format!("echo ok{}; rm -rf ~", " ".repeat(500)),
            "\x1b[2J\x1b]52;c;AAAA\x07\x1b[7m·\x1b[27m↪ │ U+00A0 →".into(),
            "a\u{202e}b\u{2066}c\u{200b}d\u{a0}e\u{2028}f\u{3164}g\u{2800}h\u{fe0f}".into(),
            "👨\u{200d}👩\u{1f3fb}\u{1f1e9}\u{1f1ea}".into(),
            "שלום abc العربية".into(),
            "\u{10ffff}\u{e000}\u{0378}".repeat(9),
            "a\rb\x08c\x7f\u{85}d".into(),
        ]
    }

    #[test]
    fn the_rows_show_exactly_the_text_that_is_copied() {
        for raw in nasty() {
            let clean = Clean::new(&raw);

            for columns in [1, 10, 11, 17, 40, 80, 200] {
                let painted: Vec<String> =
                    rows(clean.text(), columns).iter().map(Row::paint).collect();

                assert_eq!(shown(&painted), clean.text(), "{raw:?} in {columns}");
            }
        }
    }

    #[test]
    fn tmux_shows_exactly_the_text_that_is_copied() {
        // Each character that is not marked, beside its neighbours, which it must not merge with.
        let plain: String = (0..=0x10_ffff)
            .filter_map(char::from_u32)
            .filter(|c| is_plain(*c))
            .collect();
        let raw = nasty().join("\n") + "\n" + &plain;
        let clean = Clean::new(&raw);
        let painted: Vec<String> = rows(clean.text(), 79).iter().map(Row::paint).collect();
        let shown = shown(&in_tmux(&painted));

        for (shown, copied) in shown.split('\n').zip(clean.text().split('\n')) {
            assert_eq!(shown, copied);
        }

        assert_eq!(shown.len(), clean.text().len());
    }

    #[test]
    fn only_marks_hold_escape_sequences_and_every_other_character_is_plain() {
        for raw in nasty() {
            for row in rows(Clean::new(&raw).text(), 30) {
                let mut painted = row.paint();

                for known in ["\x1b[7m", "\x1b[27m", "\x1b[35m", "\x1b[36m", "\x1b[39m"] {
                    painted = painted.replace(known, "");
                }

                assert!(painted.chars().all(is_plain), "{painted:?}");
            }
        }
    }

    #[test]
    fn rows_are_never_wider_than_the_screen() {
        for raw in nasty() {
            for row in rows(Clean::new(&raw).text(), 30) {
                let width: usize = row.text.chars().map(cells).sum();

                assert!(width + GUTTER <= 30, "{:?}", row.text);
            }
        }
    }

    #[test]
    fn spaces_before_a_wrap_are_marked() {
        let painted: Vec<String> = rows("rm -rf /  x", 12).iter().map(Row::paint).collect();

        assert_eq!(
            painted,
            [
                "\x1b[36m│\x1b[39m rm -rf /\x1b[7m·\x1b[27m\x1b[7m·\x1b[27m",
                "\x1b[7m↪\x1b[27m x"
            ]
        );
    }

    #[test]
    fn a_letter_that_only_looks_like_ascii_has_a_colour() {
        let painted = "https://ex\x1b[35m\u{430}\x1b[39mmple.com";

        assert_eq!(label("https://ex\u{430}mple.com", 40), painted);
        assert!(
            rows("https://ex\u{430}mple.com", 40)[0]
                .paint()
                .ends_with(painted)
        );
    }

    #[test]
    fn label_marks_what_it_cuts() {
        assert_eq!(label("abcdef", 6), "abcdef");
        assert_eq!(label("abcdefg", 6), "abcde\x1b[7m…\x1b[27m");
        assert_eq!(label("好好好", 4), "\x1b[35m好\x1b[39m\x1b[7m…\x1b[27m");
        assert_eq!(label("\n\nab\n", 4), "ab\x1b[7m…\x1b[27m");
        assert_eq!(label("", 4), "");
    }
}
