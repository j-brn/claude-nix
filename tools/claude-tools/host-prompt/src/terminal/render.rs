//! The layout and drawing of a question on the screen.

use std::time::Duration;
use std::{mem, slice, str};

use ratatui_core::buffer::{Buffer, Cell, CellWidth};
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::text::Span;
use ratatui_core::widgets::Widget;

use super::input::{RED, View};
use super::wire::Question;

/// Starts a line of a question's text that quotes the requester. The terminal prompt repeats it on
/// every row of that line, and a requester held to ASCII cannot write it.
pub const MARK: &str = "» ";

const MIN_COLS: usize = 24;
const GUTTER: &str = "| ";
const WAIT: &str = "Wait 1 s without typing";
const TOO_SMALL: &str = "The window is too small to answer. Enlarge it, or press Esc to deny.";
const HEADER: &str =
    "Session screen when this prompt was shown. Written by the session, not by this prompt.";
const SCREEN_HINT: &str = "Up/Down and PgUp/PgDn scroll, Tab returns to the prompt, Esc denies.";
const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
const BLUE: Style = Style::new().fg(Color::Indexed(4));
const TITLE: Style = BLUE.add_modifier(Modifier::BOLD);
const URGENT: Style = RED.add_modifier(Modifier::BOLD);

impl Question<'_> {
    pub(super) fn render(
        &self,
        checked: &[bool],
        at: usize,
        armed: bool,
        left: Duration,
        (cols, rows): (u16, u16),
    ) -> (Buffer, bool) {
        // The border and the blank cell inside it take two columns and one row on each side.
        let (lines, fits) = self.layout(
            checked,
            at,
            usize::from(cols.saturating_sub(4)),
            usize::from(rows.saturating_sub(2)),
        );

        finish(lines, fits, armed, left, (cols, rows), Style::new(), true)
    }

    pub(super) fn screen(
        &self,
        top: usize,
        armed: bool,
        left: Duration,
        (cols, rows): (u16, u16),
    ) -> (Buffer, bool, View) {
        let width = usize::from(cols);
        let mut lines = Vec::new();
        let mut body = Vec::new();
        let mut hint = Vec::new();

        push(&mut lines, width, TITLE, "", "", HEADER);
        push(&mut hint, width, TITLE, "", "", SCREEN_HINT);

        // Every row of session text keeps the gutter, so none can pass for this prompt's own.
        for line in self.context.split('\n') {
            push(&mut body, width, Style::new(), GUTTER, GUTTER, line);
        }

        let page = usize::from(rows).saturating_sub(lines.len() + hint.len() + 2);
        let top = top.min(body.len().saturating_sub(page));
        let fits = width >= MIN_COLS && page > 0;

        if fits {
            let window = body.into_iter().skip(top).take(page);

            lines.extend(window.map(|row| drawable(row, cols)));
            lines.extend(hint);
        } else {
            lines = too_small(width);
        }

        let (frame, fits) = finish(lines, fits, armed, left, (cols, rows), TITLE, false);

        (frame, fits, View::Screen { top, page })
    }

    fn layout(
        &self,
        checked: &[bool],
        at: usize,
        cols: usize,
        rows: usize,
    ) -> (Vec<(Style, String)>, bool) {
        let mut lines = Vec::new();
        let blank = (Style::new(), String::new());
        let mark = |i: usize| if i == at { '>' } else { ' ' };
        let quoted = format!("{GUTTER}{MARK}");

        if !self.title.is_empty() {
            push(&mut lines, cols, TITLE, "", "", self.title);
            lines.push(blank.clone());
        }

        for line in self.text.split('\n') {
            let (gutter, line) = line
                .strip_prefix(MARK)
                .map_or((GUTTER, line), |line| (&quoted, line));

            push(&mut lines, cols, BOLD, gutter, gutter, line);
        }

        lines.push(blank.clone());

        for (i, (row, on)) in self.rows.iter().zip(checked).enumerate() {
            let first = format!("{} [{}] ", mark(i), if *on { 'x' } else { ' ' });
            let rest = format!("{GUTTER}{:1$}", "", first.len() - GUTTER.len());
            let style = if i == at { BOLD } else { Style::new() };

            push(
                &mut lines,
                cols,
                style,
                &first,
                &rest,
                &format!("{}  {}  {}", row[0], row[1], row[2]),
            );
        }

        if !self.rows.is_empty() {
            lines.push(blank);
        }

        for (i, (label, style, _)) in (self.rows.len()..).zip(self.entries()) {
            let style = if i == at {
                style.add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };

            push(
                &mut lines,
                cols,
                style,
                &format!("{} ", mark(i)),
                GUTTER,
                label,
            );
        }

        push(&mut lines, cols, Style::new(), "", "", &self.key_hint());

        // Text from the request must not draw an edge of the border `render` puts around it.
        for (_, line) in &mut lines {
            *line = line.replace(|c| ('\u{2500}'..='\u{257f}').contains(&c), "\u{fffd}");
        }

        // The countdown and the wait line below these are never wider than MIN_COLS.
        if cols >= MIN_COLS && lines.len() + 2 <= rows {
            (lines, true)
        } else {
            (too_small(cols), false)
        }
    }

    fn key_hint(&self) -> String {
        let (tab, none) = if self.context.is_empty() {
            ("", " No session screen was captured.")
        } else {
            ("Tab shows the session screen, ", "")
        };

        if self.pick {
            format!("Up/Down move, Space toggles a row, Enter confirms, {tab}Esc cancels.{none}")
        } else {
            format!("Up/Down move, Enter confirms, {tab}Esc denies.{none}")
        }
    }
}

fn too_small(cols: usize) -> Vec<(Style, String)> {
    wrap(TOO_SMALL, cols)
        .into_iter()
        .map(|line| (Style::new(), line))
        .collect()
}

// A row that would not draw as laid out loses its non-ASCII characters, which then take one cell
// each, so session text cannot turn its screen into the too-small frame.
fn drawable(row: (Style, String), cols: u16) -> (Style, String) {
    let (frame, pad, top) = draw(slice::from_ref(&row), cols, 1);

    if shows(&frame, pad, top, slice::from_ref(&row)) {
        return row;
    }

    let (style, line) = row;

    (
        style,
        line.chars()
            .map(|c| if c.is_ascii() { c } else { '\u{fffd}' })
            .collect(),
    )
}

fn finish(
    mut lines: Vec<(Style, String)>,
    mut fits: bool,
    armed: bool,
    left: Duration,
    (cols, rows): (u16, u16),
    normal: Style,
    border: bool,
) -> (Buffer, bool) {
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    let countdown = if secs <= 10 { URGENT } else { normal };
    let tail = [
        (countdown, format!("Time left: {secs} s")),
        (
            normal,
            if armed {
                String::new()
            } else {
                WAIT.to_string()
            },
        ),
    ];

    lines.extend(tail.clone());

    let (mut frame, pad, top) = draw(&lines, cols, rows);

    // `cells` only estimates ratatui's widths, so keys count only if the rows show the layout.
    fits = fits
        && shows(&frame, pad, top, &lines)
        && (!border || boxed(&mut frame, pad, top, lines.len()));

    if !fits {
        lines = too_small(usize::from(cols));
        lines.extend(tail);
        frame = draw(&lines, cols, rows).0;
    }

    (frame, fits)
}

// The right edge follows the cells the rows occupy, not the `cells` estimate, so it never covers
// text.
fn boxed(frame: &mut Buffer, pad: u16, top: u16, height: usize) -> bool {
    let area = frame.area;
    let bottom = usize::from(top) + height;

    if pad < 2 || top < 1 || bottom >= usize::from(area.height) {
        return false;
    }

    // Below the window's height, so it fits.
    let bottom = bottom as u16;
    let end = (top..bottom)
        .flat_map(|y| (0..area.width).map(move |x| (x, y)))
        .filter(|&at| frame[at].symbol() != " ")
        .map(|at| at.0 + frame[at].cell_width())
        .max()
        .unwrap_or(pad);

    if end + 1 >= area.width {
        return false;
    }

    let (left, right) = (pad - 2, end + 1);
    let rule = "─".repeat(usize::from(right - left - 1));

    frame.set_string(left, top - 1, format!("┌{rule}┐"), BLUE);
    frame.set_string(left, bottom, format!("└{rule}┘"), BLUE);

    for y in top..bottom {
        frame.set_string(left, y, "│", BLUE);
        frame.set_string(right, y, "│", BLUE);
    }

    true
}

fn draw(lines: &[(Style, String)], cols: u16, rows: u16) -> (Buffer, u16, u16) {
    let mut buf = Buffer::empty(Rect::new(0, 0, cols, rows));
    // Centring uses the `cells` estimate; `shows` refuses a frame whose rows differ from the layout.
    let width = lines
        .iter()
        .map(|(_, line)| line.chars().map(cells).sum::<usize>())
        .max()
        .unwrap_or(0);
    let pad = cols.saturating_sub(u16::try_from(width).unwrap_or(u16::MAX)) / 2;
    let top = rows.saturating_sub(u16::try_from(lines.len()).unwrap_or(u16::MAX)) / 2;

    for ((style, line), y) in lines.iter().zip(top..) {
        Span::styled(line, *style).render(Rect::new(pad, y, cols - pad, 1), &mut buf);
    }

    (buf, pad, top)
}

fn shows(buf: &Buffer, pad: u16, top: u16, lines: &[(Style, String)]) -> bool {
    let width = usize::from(buf.area.width);

    lines.iter().zip(usize::from(top)..).all(|((_, line), y)| {
        let row = buf
            .content
            .get(y * width..(y + 1) * width)
            .unwrap_or_default();
        let shown = emitted(row).map(Cell::symbol).collect::<String>();
        let want = format!("{:1$}{line}", "", usize::from(pad));

        shown.trim_end_matches(' ') == want.trim_end_matches(' ')
    })
}

// No style sets a background, and `Cell::style` reports an unset colour as `Reset`: both stay
// the terminal's own.
fn sgr(style: Style) -> String {
    let bold = if style.add_modifier.contains(Modifier::BOLD) {
        ";1"
    } else {
        ""
    };

    match style.fg {
        Some(Color::Indexed(n)) => format!("\x1b[0{bold};38;5;{n}m"),
        _ => format!("\x1b[0{bold}m"),
    }
}

pub(super) fn paint(buf: &Buffer) -> String {
    let mut out = format!("{}\x1b[H\x1b[2J", sgr(Style::new()));

    for (y, row) in buf
        .content
        .chunks(usize::from(buf.area.width.max(1)))
        .enumerate()
    {
        let Some(last) = row
            .iter()
            .rposition(|c| c.symbol() != " " || c.style() != Cell::EMPTY.style())
        else {
            continue;
        };
        let mut style = Cell::EMPTY.style();

        out += &format!("\x1b[{};1H{}\x1b[K", y + 1, sgr(Style::new()));

        for cell in emitted(&row[..=last]) {
            if cell.style() != style {
                style = cell.style();
                out += &sgr(style);
            }

            out += cell.symbol();
        }
    }

    out
}

// The terminal draws a wide grapheme over the cells after it, so those cells are never sent.
fn emitted(row: &[Cell]) -> impl Iterator<Item = &Cell> {
    let mut hidden = 0;

    row.iter().filter(move |cell| {
        if hidden > 0 {
            hidden -= 1;
            return false;
        }

        hidden = cell.cell_width().saturating_sub(1);
        true
    })
}

fn push(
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

fn wrap(line: &str, width: usize) -> Vec<String> {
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

fn cells(c: char) -> usize {
    // The layout's estimate, made without a width table; `shows` refuses rows that differ from it.
    if c.is_ascii() { 1 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::fixture::{question, shapes};
    use crate::terminal::input::{Act, GREEN, Key, View, YELLOW};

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

    fn layout(
        question: &Question,
        checked: &[bool],
        at: usize,
        cols: usize,
        rows: usize,
    ) -> (Vec<String>, bool) {
        let (lines, fits) = question.layout(checked, at, cols, rows);

        (lines.into_iter().map(|(_, line)| line).collect(), fits)
    }

    fn rows(buf: &Buffer) -> Vec<String> {
        buf.content
            .chunks(buf.area.width.max(1).into())
            .map(|row| {
                row.iter()
                    .map(Cell::symbol)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn render_uses_the_terminal_colours_and_centres_the_prompt() {
        let ask = question(false, "Window", "line one\nline two");
        let (frame, _) = ask.render(&[], 0, false, Duration::from_secs(11), (80, 24));
        let hint = "Up/Down move, Enter confirms, Esc denies. No session screen was captured.";
        let pad = " ".repeat((80 - hint.len()) / 2);
        let top = (24 - 11) / 2;
        let style = |frame: &Buffer, x: u16, y: u16| frame[(x, top + y)].style();
        let cell = |style: Style| Cell::EMPTY.style().patch(style);
        let x = u16::try_from(pad.len()).unwrap();
        let framed = |line: &str| format!("{}│ {line:1$} │", &pad[2..], hint.len());

        assert_eq!(rows(&frame)[usize::from(top)], framed("T"));
        assert_eq!(
            rows(&frame)[usize::from(top) + 5..usize::from(top) + 8],
            ["> Allow", "  Window", "  Deny"].map(framed)
        );
        assert_eq!(rows(&frame)[usize::from(top) + 10], framed(WAIT));
        assert!(frame.content.iter().all(|cell| cell.bg == Color::Reset));
        assert_eq!(style(&frame, 0, 0), Cell::EMPTY.style());
        assert_eq!(style(&frame, x, 0), cell(TITLE));
        assert!(
            (x..x + 7).all(|x| style(&frame, x, 5) == cell(GREEN.add_modifier(Modifier::BOLD)))
        );
        assert!((x..x + 8).all(|x| style(&frame, x, 6) == Cell::EMPTY.style()));
        assert!((x..x + 10).all(|x| style(&frame, x, 2) == cell(BOLD)));
        assert_ne!(style(&frame, x, 9), cell(URGENT));

        let (frame, _) = ask.render(&[], 2, true, Duration::from_secs(10), (80, 24));

        assert!((x..x + 15).all(|x| style(&frame, x, 9) == cell(URGENT)));
        assert!((x..x + 6).all(|x| style(&frame, x, 7) == cell(RED.add_modifier(Modifier::BOLD))));
        assert_eq!(rows(&frame)[usize::from(top) + 10], framed(""));

        let (frame, _) = ask.render(&[], 1, true, Duration::from_secs(10), (80, 24));

        assert!(
            (x..x + 8).all(|x| style(&frame, x, 6) == cell(YELLOW.add_modifier(Modifier::BOLD)))
        );

        let hostile = Question {
            title: "a\x1b[0mb",
            ..question(false, "w\x1b[0m", "c\x1b[0md")
        };
        let (frame, fits) = hostile.render(&[], 0, false, Duration::from_secs(5), (80, 24));

        assert!(fits);
        assert!(
            frame
                .content
                .iter()
                .all(|cell| !cell.symbol().contains(char::is_control))
        );
        assert!(
            ["a\u{fffd}[0mb", "| c\u{fffd}[0md", "  w\u{fffd}[0m"]
                .iter()
                .all(|text| rows(&frame).iter().any(|line| {
                    line.strip_suffix('│')
                        .is_some_and(|line| line.trim_end().ends_with(text))
                }))
        );
    }

    #[test]
    fn render_refuses_rows_that_differ_from_the_layout() {
        let text = "\u{17d8}".repeat(40);
        let wide = question(false, "", &text);
        let behind_wide = question(false, "", "echo 好\u{1161}x");
        let shifted = Question {
            title: "\u{17d2}\u{1780}\u{93e}好",
            ..question(false, "", "x")
        };

        for ask in [wide, behind_wide, shifted] {
            let (frame, fits) = ask.render(&[], 0, false, Duration::from_secs(5), (80, 24));

            assert!(layout(&ask, &[], 0, 76, 22).1);
            assert!(!fits);
            assert!(rows(&frame).iter().any(|row| row.trim_start() == TOO_SMALL));
        }

        let ordinary = question(false, "好 é e\u{301} 😀 👍🏽", "ls 好 é e\u{301} 😀 👍🏽");

        assert!(
            ordinary
                .render(&[], 1, true, Duration::from_secs(5), (80, 24))
                .1
        );
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one property over random questions: each frame is replayed and checked against its own layout"
    )]
    #[test]
    fn render_fits_only_what_paint_shows() {
        let chars = [
            'a', ' ', 'x', '好', '\u{301}', '\u{17d2}', '\u{1780}', '\u{93e}', '\u{17d8}', '😀',
            '\u{1161}',
        ];
        let mut seed = 1_u64;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        };

        for _ in 0..3000 {
            let text = (0..next(40))
                .map(|_| chars[next(chars.len())])
                .collect::<String>();
            let ask = Question {
                title: if next(2) == 0 { "" } else { &text },
                ..question(false, "", &text)
            };
            let at = next(2);

            for ((cols, rows), armed) in [(24, 12), (40, 24), (80, 24)]
                .into_iter()
                .flat_map(|size| [(size, false), (size, true)])
            {
                let (frame, fits) =
                    ask.render(&[], at, armed, Duration::from_secs(5), (cols, rows));
                let painted = paint(&frame);

                assert!(!painted.contains("48;5;"));

                if !fits {
                    continue;
                }

                let (mut lines, _) =
                    ask.layout(&[], at, usize::from(cols - 4), usize::from(rows - 2));
                let wait = if armed { "" } else { WAIT };
                let tail = ["Time left: 5 s", wait].map(|t| (Style::new(), t.to_string()));
                lines.extend(tail);
                let (_, pad, top) = draw(&lines, cols, rows);
                let mut screen = vec![String::new(); usize::from(rows)];
                let mut y = 0;
                let mut out = painted.chars();

                while let Some(c) = out.next() {
                    if c == '\x1b' {
                        let mut code = String::new();

                        for c in out.by_ref() {
                            code.push(c);

                            if c.is_ascii_alphabetic() {
                                break;
                            }
                        }

                        if let Some(row) = code.strip_suffix(";1H") {
                            y = row[1..].parse::<usize>().unwrap() - 1;
                        }
                    } else {
                        screen[y].push(c);
                    }
                }

                let edge = " ".repeat(usize::from(pad) - 2);
                let bottom = usize::from(top) + lines.len();
                let rule = screen[bottom].strip_prefix(&edge).unwrap().replace('─', "");

                assert_eq!(rule, "└┘");
                assert_eq!(
                    screen[usize::from(top) - 1],
                    screen[bottom].replace('└', "┌").replace('┘', "┐")
                );

                let width = usize::from(cols);
                let cells = |y: usize| &frame.content[y * width..(y + 1) * width];
                let right = cells(usize::from(top) - 1)
                    .iter()
                    .position(|cell| cell.symbol() == "┐")
                    .unwrap();

                for ((_, line), y) in lines.iter().zip(usize::from(top)..) {
                    let want = format!("{edge}│ {line}");
                    let shown = screen[y].trim_end_matches(' ').strip_suffix('│').unwrap();

                    assert_eq!(shown.trim_end_matches(' '), want.trim_end_matches(' '));
                    assert_eq!(cells(y)[right].symbol(), "│");
                    assert_eq!(cells(y)[right - 1].symbol(), " ");
                    assert!(cells(y)[..right].iter().enumerate().all(|(x, cell)| {
                        cell.symbol() == " " || x + usize::from(cell.cell_width()) < right
                    }));
                    assert!(
                        cells(y)[right + 1..]
                            .iter()
                            .all(|cell| cell.symbol() == " ")
                    );
                }

                let laid = usize::from(top) - 1..=bottom;

                for (y, row) in screen.iter().enumerate().filter(|(y, _)| !laid.contains(y)) {
                    assert!(row.trim_matches(' ').is_empty(), "row {y}: {row:?}");
                }
            }
        }
    }

    #[test]
    fn paint_never_moves_inside_a_row() {
        let lines = [
            (TITLE, "T".to_string()),
            (GREEN.add_modifier(Modifier::BOLD), "> ok".to_string()),
            (Style::new(), "a好".to_string()),
        ];

        assert_eq!(
            paint(&draw(&lines, 12, 4).0),
            "\x1b[0m\x1b[H\x1b[2J\
             \x1b[1;1H\x1b[0m\x1b[K    \x1b[0;1;38;5;4mT\
             \x1b[2;1H\x1b[0m\x1b[K    \x1b[0;1;38;5;2m> ok\
             \x1b[3;1H\x1b[0m\x1b[K    a好"
        );
        assert_eq!(paint(&draw(&[], 12, 4).0), "\x1b[0m\x1b[H\x1b[2J");
    }

    #[test]
    fn render_survives_an_empty_window() {
        for size in [(0, 0), (0, 5), (5, 0), (1, 1)] {
            for ask in [question(false, "w", "x"), question(true, "", "y")] {
                let (frame, fits) = ask.render(&[true; 2], 0, true, Duration::ZERO, size);

                assert!(!fits);
                paint(&frame);
            }
        }
    }

    #[test]
    fn render_draws_a_blue_border_around_the_prompt() {
        let ask = question(false, "Window", "line one\nline two");
        let left = Duration::from_secs(30);
        let blue = Cell::EMPTY.style().patch(BLUE);

        for armed in [false, true] {
            let (frame, fits) = ask.render(&[], 0, armed, left, (80, 24));
            let shown = rows(&frame);

            assert!(fits);
            assert_eq!(shown[5], format!(" ┌{}┐", "─".repeat(75)));
            assert_eq!(shown[17], format!(" └{}┘", "─".repeat(75)));
            assert!(shown[6..17].iter().all(|row| {
                row.starts_with(" │ ") && row.ends_with(" │") && row.chars().count() == 78
            }));
            assert!(shown[..5].iter().chain(&shown[18..]).all(String::is_empty));

            for at in frame.area.positions() {
                let side = (at.x == 1 || at.x == 77) && (5..=17).contains(&at.y);
                let end = (at.y == 5 || at.y == 17) && (1..=77).contains(&at.x);

                assert_eq!(frame[at].style() == blue, side || end, "{at:?}");
            }
        }

        let text = "好".repeat(40);
        let (frame, fits) = question(false, "", &text).render(&[], 0, true, left, (80, 24));
        let y = rows(&frame)
            .iter()
            .position(|row| row.contains("| 好"))
            .unwrap();
        let y = u16::try_from(y).unwrap();

        assert!(fits);
        assert_eq!(frame[(76, y)].symbol(), "好");
        assert_eq!(frame[(78, y)].symbol(), " ");
        assert_eq!(frame[(79, y)].symbol(), "│");
        assert_eq!(
            rows(&frame)[usize::from(y) - 3],
            format!("┌{}┐", "─".repeat(78))
        );
    }

    #[test]
    fn render_draws_no_border_around_the_session_screen_or_the_too_small_frame() {
        let q = Question {
            context: "session text",
            ..question(false, "Window", "line one\nline two")
        };
        let shifted = Question {
            title: "\u{17d2}\u{1780}\u{93e}好",
            ..question(false, "", "x")
        };
        let left = Duration::from_secs(30);
        let narrow = u16::try_from(MIN_COLS + 3).unwrap();
        let small = q.render(&[], 0, true, left, (narrow, 24)).0;

        assert!(
            rows(&small)
                .iter()
                .any(|row| row.trim_start() == "The window is too small to")
        );

        for (frame, fits) in [
            (q.screen(usize::MAX, true, left, (80, 24)).0, true),
            (small, false),
            (q.render(&[], 0, true, left, (80, 5)).0, false),
            (shifted.render(&[], 0, true, left, (80, 24)).0, false),
        ] {
            let text = rows(&frame).concat();

            assert_eq!(text.contains("Session screen"), fits);
            assert!(!text.contains(['┌', '┐', '└', '┘', '─', '│']));
        }
    }

    #[test]
    fn render_hides_box_drawing_only_in_the_prompt() {
        let q = Question {
            title: "t │ ┌",
            context: "ls │ ┌ ┘",
            ..question(false, "w ┘", "ls │ ┌ ┘")
        };
        let left = Duration::from_secs(30);
        let (frame, fits) = q.render(&[], 0, true, left, (80, 24));
        let prompt = rows(&frame);

        assert!(fits);
        assert!(
            [
                "t \u{fffd} \u{fffd}",
                "| ls \u{fffd} \u{fffd} \u{fffd}",
                "  w \u{fffd}"
            ]
            .iter()
            .all(|text| prompt.iter().any(|row| row.contains(text)))
        );
        assert!(
            prompt
                .iter()
                .all(|row| !row.contains("┌ ") && !row.contains(" ┘"))
        );

        let (frame, fits, _) = q.screen(usize::MAX, true, left, (80, 24));

        assert!(fits);
        assert!(
            rows(&frame)
                .iter()
                .any(|row| row.trim_start() == "| ls │ ┌ ┘")
        );
    }

    #[test]
    fn layout_refuses_a_window_that_is_too_small() {
        let ask = question(false, "Window", "line one\nline two");
        let (lines, fits) = layout(&ask, &[], 0, 80, 24);

        assert!(fits);
        assert_eq!(
            lines,
            [
                "T",
                "",
                "| line one",
                "| line two",
                "",
                "> Allow",
                "  Window",
                "  Deny",
                "Up/Down move, Enter confirms, Esc denies. No session screen was captured."
            ]
        );
        assert!(layout(&ask, &[], 0, 80, lines.len() + 2).1);
        assert!(!layout(&ask, &[], 0, 80, lines.len() + 1).1);
        assert!(!layout(&ask, &[], 0, MIN_COLS - 1, 24).1);
        assert_eq!(layout(&ask, &[], 0, 80, 3).0, [TOO_SMALL]);

        let long = "x".repeat(200);
        let wide = question(false, "", &long);
        let (lines, fits) = layout(&wide, &[], 0, 50, 24);

        assert!(fits);
        assert!(lines.iter().all(|line| line.len() <= 50));
        assert!(lines.contains(&format!("| {}", "x".repeat(48))));

        let pick = question(true, "", "start?");
        let slowest = Duration::from_secs(u32::MAX.into());

        for (question, checked) in [(&ask, &[][..]), (&wide, &[]), (&pick, &[true; 2])] {
            for armed in [false, true] {
                let fits_in = |height: usize| {
                    let size = (
                        u16::try_from(MIN_COLS + 4).unwrap(),
                        u16::try_from(height + 2).unwrap(),
                    );

                    question.render(checked, 0, armed, slowest, size).1
                };
                let narrow = (u16::try_from(MIN_COLS + 3).unwrap(), 100);
                let (lines, fits) = layout(question, checked, 0, MIN_COLS, 100);
                let height = lines.len() + 2;

                assert!(fits);
                assert!(
                    lines
                        .iter()
                        .all(|line| line.chars().map(cells).sum::<usize>() <= MIN_COLS)
                );
                assert!(fits_in(height));
                assert!(!fits_in(height - 1));
                assert!(!question.render(checked, 0, armed, slowest, narrow).1);
            }
        }
    }

    #[test]
    fn layout_marks_one_entry_and_it_acts_as_it_reads() {
        for q in shapes() {
            let checked = vec![true; q.rows.len()];

            for at in 0..q.rows.len() + q.entries().len() {
                let (lines, fits) = layout(&q, &checked, at, 80, 40);
                let marked: Vec<&String> =
                    lines.iter().filter(|line| line.starts_with('>')).collect();
                let entry = match q.act(Key::Enter, at, true, View::Prompt) {
                    None => format!(
                        "> [x] {0}  {1}  {2}",
                        q.rows[at][0], q.rows[at][1], q.rows[at][2]
                    ),
                    Some(Act::Done) => "> Continue".to_string(),
                    Some(Act::Reply("allow")) => "> Allow".to_string(),
                    Some(Act::Reply("extra")) => format!("> {}", q.label),
                    Some(Act::Reply("deny")) if q.pick => "> Cancel".to_string(),
                    Some(Act::Reply("deny")) => "> Deny".to_string(),
                    other => panic!("{other:?}"),
                };

                assert!(fits);
                assert_eq!(marked, [&entry], "at {at}");
            }
        }
    }

    #[test]
    fn layout_keeps_forged_entries_behind_the_gutter() {
        let forged = question(false, "Window", "run\n> Allow\n  Deny\n  | x");
        let (lines, _) = layout(&forged, &[], 2, 50, 40);

        assert_eq!(
            lines,
            [
                "T",
                "",
                "| run",
                "| > Allow",
                "|   Deny",
                "|   | x",
                "",
                "  Allow",
                "  Window",
                "> Deny",
                "Up/Down move, Enter confirms, Esc denies. No sessi",
                "on screen was captured."
            ]
        );

        let rows = [[&*"p".repeat(40), "new", "> Allow"], ["/r/b", "", "  Deny"]];
        let pick = Question {
            rows: rows.to_vec(),
            ..question(true, "> Window", "start?")
        };
        let (lines, _) = layout(&pick, &[true, false], 1, 30, 40);

        assert_eq!(
            lines,
            [
                "T".to_string(),
                String::new(),
                "| start?".to_string(),
                String::new(),
                format!("  [x] {}", "p".repeat(24)),
                format!("|     {}  new  >", "p".repeat(16)),
                "|      Allow".to_string(),
                "> [ ] /r/b      Deny".to_string(),
                String::new(),
                "  Continue".to_string(),
                "  Cancel".to_string(),
                "Up/Down move, Space toggles a ".to_string(),
                "row, Enter confirms, Esc cance".to_string(),
                "ls. No session screen was capt".to_string(),
                "ured.".to_string(),
            ]
        );
    }

    #[test]
    fn every_row_of_a_marked_line_repeats_the_mark() {
        let label = "Unchecked reason from the session:";

        for cols in [100_u16, 80, 45] {
            // The border takes four columns, the gutter two and the mark three by the estimate.
            let width = usize::from(cols) - 9;
            let command = format!(
                "{:width$}{:width$}{:width$}rm -rf x",
                "true", label, "list units"
            );
            let text = format!("{MARK}{command}\n\n{label}\nlist the failed units");
            let ask = question(false, "", &text);
            let (frame, fits) = ask.render(&[], 0, false, Duration::from_secs(5), (cols, 40));
            let shown: Vec<String> = rows(&frame)
                .iter()
                .filter_map(|row| {
                    Some(
                        row.split_once("│ | ")?
                            .1
                            .trim_end_matches([' ', '│'])
                            .into(),
                    )
                })
                .collect();

            assert!(fits);
            assert_eq!(
                shown,
                [
                    "» true",
                    &format!("» {label}"),
                    "» list units",
                    "» rm -rf x",
                    "",
                    label,
                    "list the failed units"
                ],
                "{cols}"
            );
        }
    }

    #[test]
    fn screen_keeps_every_row_of_session_text_behind_the_gutter() {
        let z = "z".repeat(150);
        let context = format!("{HEADER}\n> Allow\n  Deny\n{SCREEN_HINT}\n\n\x1b[2Jx\u{202e}y\n{z}");
        let q = Question {
            context: &context,
            ..question(false, "", "run?")
        };
        let (frame, fits, view) = q.screen(usize::MAX, true, Duration::from_secs(30), (120, 40));
        let top = (40 - 12) / 2;

        assert!(fits);
        assert_eq!(view, View::Screen { top: 0, page: 36 });
        assert_eq!(
            rows(&frame)[top..top + 12],
            [
                HEADER.to_string(),
                format!("| {HEADER}"),
                "| > Allow".to_string(),
                "|   Deny".to_string(),
                format!("| {SCREEN_HINT}"),
                "|".to_string(),
                "| \u{fffd}[2Jx\u{fffd}y".to_string(),
                format!("| {}", &z[..118]),
                format!("| {}", &z[118..]),
                SCREEN_HINT.to_string(),
                "Time left: 30 s".to_string(),
                String::new(),
            ]
        );
        assert!(rows(&frame)[..top].iter().all(String::is_empty));
        assert!(rows(&frame)[top + 12..].iter().all(String::is_empty));
        assert_eq!(
            frame[(0, u16::try_from(top).unwrap())].style(),
            Cell::EMPTY.style().patch(TITLE)
        );
        let style = |row: usize| frame[(0, u16::try_from(top + row).unwrap())].style();
        assert_eq!(style(9), Cell::EMPTY.style().patch(TITLE));
        assert_eq!(style(10), Cell::EMPTY.style().patch(TITLE));
        assert_eq!(style(2), Cell::EMPTY.style());
        assert!(frame.content.iter().all(|cell| cell.bg == Color::Reset));
        assert_eq!(
            layout(&q, &[], 0, 120, 40).0.last().unwrap(),
            "Up/Down move, Enter confirms, Tab shows the session screen, Esc denies."
        );
    }

    #[test]
    fn screen_scrolls_within_the_context() {
        let context = (0..100)
            .map(|i| format!("l{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let q = Question {
            context: &context,
            ..question(true, "", "start?")
        };
        let left = Duration::from_secs(30);
        let window = |top, size| {
            let (frame, fits, view) = q.screen(top, false, left, size);
            let shown: Vec<String> = rows(&frame)
                .into_iter()
                .filter_map(|row| Some(row.trim_start().strip_prefix("| ")?.to_string()))
                .collect();

            (shown, fits, view)
        };
        let lines =
            |range: std::ops::Range<usize>| range.map(|i| format!("l{i}")).collect::<Vec<_>>();

        // The header takes two rows at 80 columns, the hint one and the tail two.
        assert_eq!(
            window(usize::MAX, (80, 14)),
            (lines(91..100), true, View::Screen { top: 91, page: 9 })
        );
        assert_eq!(window(5000, (80, 14)).2, View::Screen { top: 91, page: 9 });
        assert_eq!(
            window(0, (80, 14)),
            (lines(0..9), true, View::Screen { top: 0, page: 9 })
        );
        assert_eq!(window(91, (80, 30)).2, View::Screen { top: 75, page: 25 });
        assert_eq!(
            window(91, (80, 200)),
            (lines(0..100), true, View::Screen { top: 0, page: 195 })
        );

        let narrow = u16::try_from(MIN_COLS - 1).unwrap();

        for size in [(80, 5), (narrow, 40), (0, 0), (0, 5), (5, 0), (1, 1)] {
            let (frame, fits, _) = q.screen(usize::MAX, true, Duration::ZERO, size);

            assert!(!fits, "{size:?}");
            assert!(
                rows(&frame)
                    .iter()
                    .all(|row| !row.trim_start().starts_with('|'))
            );
            paint(&frame);
        }
    }

    #[test]
    fn screen_draws_any_session_text_and_keeps_scrolling() {
        let width3 = "\u{17d8}".repeat(40);
        let ordinary = "ok 好 é e\u{301} 😀 👍🏽";
        let context = [
            ordinary,
            &width3,
            "echo 好\u{1161}x",
            "\u{17d2}\u{1780}\u{93e}好",
        ]
        .repeat(10)
        .join("\n");
        let q = Question {
            context: &context,
            ..question(false, "", "run?")
        };
        let left = Duration::from_secs(30);
        let (frame, fits, view) = q.screen(usize::MAX, true, left, (80, 24));
        let shown = rows(&frame);

        assert!(fits);
        assert_eq!(view, View::Screen { top: 31, page: 19 });
        assert!(
            shown
                .iter()
                .any(|row| row.trim_start().starts_with("| ok 好") && !row.contains('\u{fffd}'))
        );
        assert!(
            shown
                .iter()
                .any(|row| row.trim_start() == format!("| {}", "\u{fffd}".repeat(39)))
        );
        assert!(shown.iter().all(|row| !row.contains(TOO_SMALL)));

        let Some(Act::Show(up)) = q.act(Key::PageUp, 0, fits, view) else {
            panic!("PageUp does not scroll");
        };
        let (_, fits, view) = q.screen(12, true, left, (80, 24));

        assert_eq!(up, View::Screen { top: 12, page: 19 });
        assert!(fits);
        assert_eq!(view, up);

        let chars = [
            'a', ' ', 'x', '好', '\u{301}', '\u{17d2}', '\u{1780}', '\u{93e}', '\u{17d8}', '😀',
            '\u{1161}', '\n',
        ];
        let mut seed = 7_u64;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        };

        for _ in 0..1000 {
            let context = (0..next(200))
                .map(|_| chars[next(chars.len())])
                .collect::<String>();
            let q = Question {
                context: &context,
                ..question(true, "", "start?")
            };

            for size in [(24, 12), (40, 24), (80, 24)] {
                for top in [0, 3, usize::MAX] {
                    assert!(q.screen(top, false, left, size).1, "{context:?} {size:?}");
                }
            }
        }
    }
}
