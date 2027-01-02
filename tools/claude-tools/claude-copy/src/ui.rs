//! The popup: the list of what can be copied, and the preview of the selected text.

mod keys;
mod preview;
mod terminal;

use std::io;
use std::os::fd::AsFd;

use host_service::wrap_words;
use jiff::Timestamp;

use crate::transcript::{Entry, Kind};
use keys::Key;
use preview::{Row, label, rows};
use terminal::{Event, Terminal};

/// The smallest screen with a preview; the line below the preview fits in it.
const MIN_COLUMNS: usize = 32;
const MIN_PAGE: usize = 3;
const KEYS: &str = "Enter copies, Esc closes, PgUp/PgDn scroll";

/// Lets the user choose one of the `entries` of `session`, which are not empty, or none.
///
/// # Errors
///
/// Fails when the terminal cannot be used.
pub(crate) fn choose<'a>(session: &str, entries: &'a [Entry]) -> io::Result<Option<&'a Entry>> {
    let mut terminal = Terminal::open(io::stdin().as_fd())?;
    let mut list = List {
        session: host_service::json_string(session),
        entries,
        selected: 0,
        top: 0,
    };

    loop {
        let size = terminal.size();
        let layout = list.layout(size, Timestamp::now());

        terminal.show(size.1, &list.paint(size.0, layout.as_ref()))?;

        match terminal.event(size)? {
            Event::End | Event::Key(Key::Close) => return Ok(None),
            Event::Key(Key::Enter) if layout.is_some() && !list.entry().is_too_large() => {
                return Ok(Some(list.entry()));
            }
            Event::Key(key) => list.press(key, layout.as_ref()),
            Event::Resized => {}
        }
    }
}

/// Shows `message` until a key is pressed.
pub(crate) fn report(message: &str) {
    let message = message.replace(|c: char| !matches!(c, ' '..='~'), "?");

    if wait_for_key(&message).is_err() {
        eprintln!("claude-copy: {message}");
    }
}

fn wait_for_key(message: &str) -> io::Result<()> {
    let mut terminal = Terminal::open(io::stdin().as_fd())?;

    loop {
        let size = terminal.size();
        let mut rows = styled("1;31", message, size.0);

        rows.extend(styled("0", "Press any key to close.", size.0));
        terminal.show(size.1, &rows)?;

        if !matches!(terminal.event(size)?, Event::Resized) {
            return Ok(());
        }
    }
}

struct List<'a> {
    /// The name of the session, quoted and in printable ASCII.
    session: String,
    entries: &'a [Entry],
    selected: usize,
    /// The first row of the preview on the screen.
    top: usize,
}

/// What the screen has room for.
struct Layout<'a> {
    head: Vec<String>,
    keys: Vec<String>,
    /// The rows of the list.
    list: usize,
    preview: Vec<Row<'a>>,
    /// The rows of the preview on the screen.
    page: usize,
    /// Whether the text needs more than one page, which takes a row for the notice.
    is_paged: bool,
}

impl<'a> List<'a> {
    fn entry(&self) -> &'a Entry {
        &self.entries[self.selected]
    }

    // `None` when the screen is too small to show the text.
    fn layout(&self, (columns, lines): (usize, usize), now: Timestamp) -> Option<Layout<'a>> {
        if columns < MIN_COLUMNS {
            return None;
        }

        let head = self.head(columns, now);
        let keys = styled("2", KEYS, columns);
        let room = lines.checked_sub(head.len() + keys.len() + 1)?;
        let preview = rows(self.entry().text.text(), columns);
        let split = |room: usize| {
            let list = self.entries.len().min(room / 3).max(1);

            (list, room.saturating_sub(list))
        };
        let is_paged = preview.len() > split(room).1;
        let (list, page) = split(room.saturating_sub(usize::from(is_paged)));

        if page < MIN_PAGE {
            return None;
        }

        Some(Layout {
            head,
            keys,
            list,
            preview,
            page,
            is_paged,
        })
    }

    fn head(&self, columns: usize, now: Timestamp) -> Vec<String> {
        let entry = self.entry();
        let text = entry.text.text();
        let lines = text.split('\n').count();
        let kind = match entry.kind {
            Kind::Code => "code block",
            Kind::Link => "link",
        };
        let about = [
            Some(format!("{} of {}", self.selected + 1, self.entries.len())),
            Some(kind.into()),
            Some(age(entry.answered, now)),
        ];
        let size = [
            Some(count(lines, "line")),
            Some(count(text.len(), "byte")),
            (!text.is_ascii()).then(|| "non-ASCII".into()),
            (entry.text.removed() > 0)
                .then(|| count(entry.text.removed(), "hidden character") + " removed"),
        ];
        let mut head = vec![format!("\x1b[1m{}\x1b[0m", label(&self.session, columns))];

        head.extend(styled("1", &joined(&about), columns));
        head.extend(styled("1", &joined(&size), columns));

        if entry.is_too_large() {
            head.extend(styled("1;31", "Too large to copy.", columns));
        } else if lines > 1 {
            let warning =
                format!("{lines} lines: a shell without bracketed paste runs them on paste.");

            head.extend(styled("1;31", &warning, columns));
        }

        head
    }

    fn press(&mut self, key: Key, layout: Option<&Layout>) {
        match (key, layout) {
            (Key::Up, _) => self.select(self.selected.saturating_sub(1)),
            (Key::Down, _) => self.select((self.selected + 1).min(self.entries.len() - 1)),
            (Key::PageUp, Some(layout)) => {
                self.top = layout.top(self.top).saturating_sub(layout.page);
            }
            (Key::PageDown, Some(layout)) => {
                self.top = layout.top(layout.top(self.top) + layout.page);
            }
            (Key::PageUp | Key::PageDown | Key::Enter | Key::Close | Key::Other, _) => {}
        }
    }

    fn select(&mut self, entry: usize) {
        if entry != self.selected {
            self.selected = entry;
            self.top = 0;
        }
    }

    fn paint(&self, columns: usize, layout: Option<&Layout>) -> Vec<String> {
        let Some(layout) = layout else {
            return styled("1;31", "Make the window larger, Esc closes.", columns);
        };
        let first = self.selected / layout.list * layout.list;
        let mut rows = Vec::new();

        for (i, entry) in self
            .entries
            .iter()
            .enumerate()
            .skip(first)
            .take(layout.list)
        {
            let mark = if i == self.selected {
                "\x1b[7m>\x1b[27m"
            } else {
                " "
            };

            rows.push(format!("{mark} {}", label(entry.text.text(), columns - 2)));
        }

        rows.resize(layout.list, String::new());
        rows.extend_from_slice(&layout.head);
        rows.extend(layout.notice(self.top));
        rows.extend(layout.visible(self.top));
        rows.extend_from_slice(&layout.keys);

        rows
    }
}

impl Layout<'_> {
    // `top`, or the last row from which the preview fills its page.
    fn top(&self, top: usize) -> usize {
        top.min(self.preview.len().saturating_sub(self.page))
    }

    // The row above the preview that says how much of the text is below the page.
    fn notice(&self, top: usize) -> Option<String> {
        let below = self.preview.len().saturating_sub(self.top(top) + self.page);

        self.is_paged.then(|| match below {
            0 => String::new(),
            _ => format!(
                "\x1b[1;31mcontinues below, {}\x1b[0m",
                count(below, "more row")
            ),
        })
    }

    // The page of the preview from row `top` on and the line that says which part it is.
    fn visible(&self, top: usize) -> Vec<String> {
        let top = self.top(top);
        let end = (top + self.page).min(self.preview.len());
        let lines = |rows: &[Row]| rows.iter().filter(|row| !row.is_continued()).count();
        let mut position = format!(
            "\x1b[2mlines {}-{} of {}\x1b[22m",
            lines(&self.preview[..=top]),
            lines(&self.preview[..end]),
            lines(&self.preview),
        );
        let mut rows: Vec<String> = self.preview[top..end].iter().map(Row::paint).collect();

        for (arrow, more) in [("↑", top > 0), ("↓", end < self.preview.len())] {
            if more {
                position.push_str(&format!(" \x1b[7m{arrow}\x1b[27m"));
            }
        }

        rows.resize(self.page, String::new());
        rows.push(position);

        rows
    }
}

// `text`, which is printable ASCII, in rows of at most `columns` with the SGR attributes `style`.
fn styled(style: &str, text: &str, columns: usize) -> Vec<String> {
    wrap_words(text, columns.max(1))
        .split('\n')
        .map(|row| format!("\x1b[{style}m{row}\x1b[0m"))
        .collect()
}

fn joined(parts: &[Option<String>]) -> String {
    parts
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn count(number: usize, unit: &str) -> String {
    format!("{number} {unit}{}", if number == 1 { "" } else { "s" })
}

fn age(answered: Option<Timestamp>, now: Timestamp) -> String {
    let Some(seconds) = answered
        .map(|answered| now.as_second() - answered.as_second())
        .filter(|seconds| *seconds >= 0)
    else {
        return "age unknown".into();
    };

    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clean::{Clean, is_plain};
    use crate::ui::preview::tests::shown;

    fn entry(text: &str) -> Entry {
        Entry {
            kind: Kind::Code,
            text: Clean::new(text),
            answered: "2027-01-02T07:30:00Z".parse().ok(),
        }
    }

    fn now() -> Timestamp {
        "2027-01-02T07:34:10Z".parse().unwrap()
    }

    fn list(entries: &[Entry]) -> List<'_> {
        List {
            session: "\"demo\"".into(),
            entries,
            selected: 0,
            top: 0,
        }
    }

    fn screen(list: &List, size: (usize, usize)) -> Vec<String> {
        list.paint(size.0, list.layout(size, now()).as_ref())
    }

    /// The rows without escape sequences.
    fn plain(rows: &[String]) -> Vec<String> {
        rows.iter()
            .map(|row| {
                let mut parts = row.split("\x1b[");
                let first = parts.next().unwrap().to_owned();

                parts.fold(first, |text, part| text + part.split_once('m').unwrap().1)
            })
            .collect()
    }

    #[test]
    fn the_screen_says_what_the_text_is() {
        let entries = [entry("echo ä\u{202e}\n\tls  "), entry("https://a.example")];
        let mut list = list(&entries);

        assert_eq!(
            plain(&screen(&list, (64, 14))),
            [
                "> echo ä…",
                "  https://a.example",
                "\"demo\"",
                "1 of 2, code block, 4 min ago",
                "2 lines, 13 bytes, non-ASCII, 1 hidden character removed",
                "2 lines: a shell without bracketed paste runs them on paste.",
                "│ echo ä",
                "│ → ls··",
                "",
                "",
                "",
                "",
                "lines 1-2 of 2",
                "Enter copies, Esc closes, PgUp/PgDn scroll",
            ]
        );

        list.press(Key::Down, list.layout((64, 14), now()).as_ref());
        assert_eq!(
            plain(&screen(&list, (64, 14)))[1..5],
            [
                "> https://a.example",
                "\"demo\"",
                "2 of 2, code block, 4 min ago",
                "1 line, 17 bytes",
            ]
        );
    }

    #[test]
    fn paging_shows_the_whole_text_and_stops_at_its_ends() {
        let text: String = (1..=84).map(|i| format!("line {i}  \n")).collect();
        let entries = [entry(&text)];
        let mut list = list(&entries);
        let size = (64, 17);
        let layout = list.layout(size, now()).unwrap();
        let mut seen: Vec<String> = Vec::new();

        loop {
            let rows = screen(&list, size);
            let page = &rows[rows.len() - 2 - layout.page..rows.len() - 2];
            let top = layout.top(list.top);

            seen.truncate(top);
            seen.extend_from_slice(page);

            let before = list.top;

            list.press(Key::PageDown, Some(&layout));

            if list.top == before {
                break;
            }
        }

        assert_eq!(shown(&seen), entries[0].text.text());
        assert!(plain(&screen(&list, size)).contains(&"lines 76-84 of 84 ↑".into()));

        for _ in 0..20 {
            list.press(Key::PageUp, Some(&layout));
        }

        assert!(plain(&screen(&list, size)).contains(&"lines 1-9 of 84 ↓".into()));
    }

    #[test]
    fn the_selection_stays_on_the_list_and_on_the_screen() {
        let entries: Vec<Entry> = (0..50).map(|i| entry(&format!("command {i}"))).collect();
        let mut list = list(&entries);

        for (key, last) in [(Key::Down, 49), (Key::Up, 0)] {
            for _ in 0..60 {
                let layout = list.layout((40, 16), now());

                list.press(key, layout.as_ref());

                let marked = format!("> command {}", list.selected);

                assert!(plain(&screen(&list, (40, 16))).contains(&marked));
            }

            assert_eq!(list.selected, last);
        }
    }

    #[test]
    fn a_screen_of_any_size_is_filled_exactly_or_says_that_it_is_too_small() {
        let large = "é\x1b[2J \n".repeat(20_000);
        let entries = [entry("ls\nls"), entry(&large), entry("x")];

        for selected in 0..entries.len() {
            let mut list = list(&entries);

            list.selected = selected;

            for columns in [1, 10, 31, 32, 40, 200] {
                for lines in [1, 8, 12, 14, 24, 60] {
                    let rows = screen(&list, (columns, lines));

                    if list.layout((columns, lines), now()).is_some() {
                        assert_eq!(rows.len(), lines);
                    } else {
                        assert!(plain(&rows).concat().starts_with('M'));
                    }

                    assert!(plain(&rows).concat().chars().all(is_plain));
                }
            }
        }

        assert!(list(&entries).layout((32, 16), now()).is_some());
    }

    #[test]
    fn a_notice_counts_the_rows_below_the_page() {
        let entries = [entry(&format!("{}\nls", "x".repeat(600)))];
        let mut list = list(&entries);
        let size = (64, 17);
        let layout = list.layout(size, now()).unwrap();
        let below = layout.preview.len() - layout.page;
        let red = format!("\x1b[1;31mcontinues below, {below} more rows\x1b[0m");

        assert!(below > 1);
        assert!(screen(&list, size).contains(&red));
        list.press(Key::PageDown, Some(&layout));
        assert!(!plain(&screen(&list, size)).concat().contains("continues"));
        assert_eq!(screen(&list, size).len(), 17);
    }

    #[test]
    fn the_selection_moves_on_a_screen_that_is_too_small() {
        let entries = [entry("a\nb"), entry("c")];
        let mut list = list(&entries);

        assert!(list.layout((40, 5), now()).is_none());
        list.press(Key::Down, None);
        assert_eq!(list.selected, 1);
        list.press(Key::Up, None);
        assert_eq!(list.selected, 0);
    }

    #[test]
    fn a_long_session_name_is_cut_with_a_mark() {
        let entries = [entry("ls")];
        let mut list = list(&entries);

        list.session = host_service::json_string(&"a\x1b[2Jé".repeat(20));

        let head = list.head(40, now());
        let name = &head[0];

        assert!(name.ends_with("\x1b[7m…\x1b[27m\x1b[0m"), "{name:?}");
        assert!(name.contains(r"a\u001b[2J\u00e9a"), "{name:?}");
        assert_eq!(plain(&head)[0].chars().count(), 40);
    }

    #[test]
    fn a_large_text_is_listed_but_named_too_large() {
        let entries = [entry(&"x".repeat(70_000))];
        let rows = plain(&screen(&list(&entries), (64, 14)));

        assert!(rows[0].starts_with("> xxx"));
        assert!(rows.contains(&"Too large to copy.".into()));
    }

    #[test]
    fn age_is_unknown_for_a_time_that_is_missing_or_ahead() {
        let at = |time: &str| age(time.parse().ok(), now());

        assert_eq!(at("2027-01-02T07:34:00Z"), "just now");
        assert_eq!(at("2027-01-02T05:34:00Z"), "2 h ago");
        assert_eq!(at("2026-12-30T05:34:00Z"), "3 d ago");
        assert_eq!(at("2027-01-02T08:34:00Z"), "age unknown");
        assert_eq!(at("x"), "age unknown");
    }
}
