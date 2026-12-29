//! The layout and drawing of a question on the screen.

use std::time::Duration;
use std::{slice, str};

use ratatui_core::buffer::{Buffer, Cell, CellWidth};
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::text::Span;
use ratatui_core::widgets::Widget;

use super::input::{RED, View};
use super::paint::emitted;
use super::text::{cells, push, wrap};
use super::wire::Question;

/// Starts a line of a question's text that quotes the requester. The terminal prompt repeats it on
/// every row of that line, and a requester held to ASCII cannot write it.
pub const MARK: &str = "» ";

pub(super) const MIN_COLS: usize = 24;
const MIN_PAGE: usize = 3;
const WAYS: [Way; 2] = [
    Way::new(true, true, None),
    Way::new(true, true, Some(MIN_PAGE)),
];
// The phrase and the warning above the text are in all of them.
const UNLOCK_WAYS: [Way; 7] = [
    WAYS[0],
    Way::new(false, true, None),
    Way::new(false, false, None),
    WAYS[1],
    Way::new(false, true, Some(MIN_PAGE)),
    Way::new(false, false, Some(MIN_PAGE)),
    Way::new(false, false, Some(1)),
];
// The countdown and the wait line, which are never wider than MIN_COLS.
const TAIL: usize = 2;
const GUTTER: &str = "| ";
const WAIT: &str = "Wait 1 s without typing";
const TOO_SMALL: &str = "The window is too small to answer. Enlarge it, or press Esc to deny.";
const HEADER: &str =
    "Session screen when this prompt was shown. Written by the session, not by this prompt.";
const SCREEN_HINT: &str = "Up/Down and PgUp/PgDn scroll, Tab returns to the prompt, Esc denies.";
pub(super) const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
pub(super) const BLUE: Style = Style::new().fg(Color::Indexed(4));
pub(super) const TITLE: Style = BLUE.add_modifier(Modifier::BOLD);
pub(super) const URGENT: Style = RED.add_modifier(Modifier::BOLD);

/// One way to lay out a question; the first that has room is taken.
#[derive(Clone, Copy)]
struct Way {
    blanks: bool,
    hint: bool,
    // The least rows of the text on a page, `None` for all of it at once.
    page: Option<usize>,
}

impl Way {
    const fn new(blanks: bool, hint: bool, page: Option<usize>) -> Self {
        Self { blanks, hint, page }
    }
}

impl Question<'_> {
    pub(super) fn render(
        &self,
        checked: &[bool],
        at: usize,
        top: usize,
        armed: bool,
        left: Duration,
        (cols, rows): (u16, u16),
    ) -> (Buffer, bool, View) {
        // The border and the blank cell inside it take two columns and one row on each side.
        let (lines, fits, view) = self.layout(
            checked,
            at,
            top,
            usize::from(cols.saturating_sub(4)),
            usize::from(rows.saturating_sub(2)),
        );

        let tail = tail(armed, left, Style::new());
        let (frame, at) = finish(lines, fits, &tail, (cols, rows), true);

        (frame, at.is_some(), view)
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

        let page = usize::from(rows).saturating_sub(lines.len() + hint.len() + TAIL);
        let top = top.min(body.len().saturating_sub(page));
        let fits = width >= MIN_COLS && page > 0;

        if fits {
            let window = body.into_iter().skip(top).take(page);

            lines.extend(window.map(|row| drawable(row, cols)));
            lines.extend(hint);
        } else {
            lines = too_small(width);
        }

        let (frame, at) = finish(lines, fits, &tail(armed, left, TITLE), (cols, rows), false);

        (frame, at.is_some(), View::Screen { top, page })
    }

    fn layout(
        &self,
        checked: &[bool],
        at: usize,
        top: usize,
        cols: usize,
        rows: usize,
    ) -> (Vec<(Style, String)>, bool, View) {
        let ways = if self.unlock.is_some() {
            &UNLOCK_WAYS[..]
        } else {
            &WAYS
        };

        ways.iter()
            .filter(|_| cols >= MIN_COLS)
            .find_map(|way| self.arrange(way, checked, at, top, cols, rows))
            .map_or_else(
                || (too_small(cols), false, View::UNSEEN),
                |(lines, view)| (lines, true, view),
            )
    }

    // `None` when the rows do not have room for it.
    fn arrange(
        &self,
        way: &Way,
        checked: &[bool],
        at: usize,
        top: usize,
        cols: usize,
        rows: usize,
    ) -> Option<(Vec<(Style, String)>, View)> {
        let blank = (Style::new(), String::new());
        let mut lines = self.head(cols);
        let mut hint = Vec::new();

        lines.extend(self.identity(cols));

        if !way.blanks {
            lines.retain(|(_, line)| !line.is_empty());
        }

        if way.hint {
            let text = self.key_hint(way.page.is_some());

            push(&mut hint, cols, Style::new(), "", "", &text);
        }

        let (body, starts) = self.body(checked, at, cols);
        let mut choices = self.choices(Some(at), cols);
        let fixed = lines.len() + choices.len() + hint.len() + TAIL;
        let stops = self.rows.len() + self.entries().len();
        let mut view = View::Prompt {
            top: 0,
            page: 0,
            from: 0,
            to: stops,
        };

        if let Some(least) = way.page {
            let total = body.len();
            let longest = wrap(&position(total, total, total, false), cols).len();
            let page = rows.saturating_sub(fixed + longest);

            if page < least {
                return None;
            }

            let top = top.min(total.saturating_sub(page));
            let end = top + page;
            let last = end >= total;

            if !last {
                choices = self.choices(None, cols);
            }

            view = View::Prompt {
                top,
                page,
                from: starts.partition_point(|&start| start < top),
                to: if last {
                    stops
                } else {
                    starts.partition_point(|&start| start < end)
                },
            };

            let mut place = Vec::new();
            let place_text = position(top + 1, end, total, last);

            push(&mut place, cols, Style::new(), "", "", &place_text);
            place.resize(longest, blank);
            lines.extend(body.into_iter().skip(top).take(page));
            lines.extend(place);
        } else {
            if fixed + body.len() + usize::from(way.blanks) > rows {
                return None;
            }

            lines.extend(body);

            if way.blanks {
                lines.push(blank);
            }
        }

        lines.extend(choices);
        lines.extend(hint);

        // Text from the request must not draw an edge of the border `render` puts around it.
        unruled(&mut lines);

        Some((lines, view))
    }

    // The rows that scroll, and where in them each checklist row starts.
    pub(super) fn body(
        &self,
        checked: &[bool],
        at: usize,
        cols: usize,
    ) -> (Vec<(Style, String)>, Vec<usize>) {
        let mut lines = Vec::new();
        let mut starts = Vec::new();
        let quoted = format!("{GUTTER}{MARK}");

        for line in self.text.split('\n') {
            let (gutter, line) = line
                .strip_prefix(MARK)
                .map_or((GUTTER, line), |line| (&quoted, line));

            push(&mut lines, cols, BOLD, gutter, gutter, line);
        }

        if !self.rows.is_empty() {
            lines.push((Style::new(), String::new()));
        }

        for (i, (row, on)) in self.rows.iter().zip(checked).enumerate() {
            let first = format!("{} [{}] ", mark(i == at), if *on { 'x' } else { ' ' });
            let rest = format!("{GUTTER}{:1$}", "", first.len() - GUTTER.len());
            let style = if i == at { BOLD } else { Style::new() };

            starts.push(lines.len());
            push(
                &mut lines,
                cols,
                style,
                &first,
                &rest,
                &format!("{}  {}  {}", row[0], row[1], row[2]),
            );
        }

        (lines, starts)
    }

    fn choices(&self, at: Option<usize>, cols: usize) -> Vec<(Style, String)> {
        let mut lines = self.failure(cols);

        for (i, (label, style, _)) in (self.rows.len()..).zip(self.entries()) {
            let marked = at == Some(i);
            let style = if marked {
                style.add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };

            push(
                &mut lines,
                cols,
                style,
                &format!("{} ", mark(marked)),
                GUTTER,
                label,
            );
        }

        lines
    }

    fn key_hint(&self, scrolls: bool) -> String {
        // The scrolling allow/deny hint with Tab has to fit one line at 80 columns.
        let (keys, shows) = if scrolls {
            ("Up/Down, PgUp/PgDn move", "Tab shows the session, ")
        } else {
            ("Up/Down move", "Tab shows the session screen, ")
        };
        let (tab, none) = if self.context.is_empty() {
            ("", " No session screen was captured.")
        } else {
            (shows, "")
        };

        if self.pick {
            format!("{keys}, Space toggles a row, Enter confirms, {tab}Esc cancels.{none}")
        } else {
            format!("{keys}, Enter confirms, {tab}Esc denies.{none}")
        }
    }
}

fn mark(marked: bool) -> char {
    if marked { '>' } else { ' ' }
}

fn position(from: usize, to: usize, total: usize, last: bool) -> String {
    let rest = if last {
        ""
    } else {
        " Scroll to the end to answer."
    };

    format!("Rows {from}-{to} of {total}.{rest}")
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

fn tail(armed: bool, left: Duration, normal: Style) -> [(Style, String); TAIL] {
    let wait = if armed { "" } else { WAIT };

    [countdown(left, normal), (normal, wait.to_string())]
}

pub(super) fn countdown(left: Duration, normal: Style) -> (Style, String) {
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);

    (
        if secs <= 10 { URGENT } else { normal },
        format!("Time left: {secs} s"),
    )
}

pub(super) fn unruled(lines: &mut [(Style, String)]) {
    for (_, line) in lines {
        *line = line.replace(|c| ('\u{2500}'..='\u{257f}').contains(&c), "\u{fffd}");
    }
}

// The frame, and where in it the first of `lines` starts when they fit.
pub(super) fn finish(
    mut lines: Vec<(Style, String)>,
    fits: bool,
    tail: &[(Style, String)],
    (cols, rows): (u16, u16),
    border: bool,
) -> (Buffer, Option<(u16, u16)>) {
    lines.extend_from_slice(tail);

    let (mut frame, pad, top) = draw(&lines, cols, rows);

    // `cells` only estimates ratatui's widths, so keys count only if the rows show the layout.
    if fits
        && shows(&frame, pad, top, &lines)
        && (!border || boxed(&mut frame, pad, top, lines.len()))
    {
        return (frame, Some((pad, top)));
    }

    lines = too_small(usize::from(cols));
    lines.extend_from_slice(tail);

    (draw(&lines, cols, rows).0, None)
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

pub(super) fn draw(lines: &[(Style, String)], cols: u16, rows: u16) -> (Buffer, u16, u16) {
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::terminal::fixture::{numbered, question, shapes, whole};
    use crate::terminal::input::{Act, GREEN, Key, View, YELLOW};
    use crate::terminal::paint::paint;

    fn layout(
        question: &Question,
        checked: &[bool],
        at: usize,
        cols: usize,
        rows: usize,
    ) -> (Vec<String>, bool) {
        let (lines, fits, _) = question.layout(checked, at, 0, cols, rows);

        (lines.into_iter().map(|(_, line)| line).collect(), fits)
    }

    fn random(mut seed: u64) -> impl FnMut(usize) -> usize {
        move |n| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        }
    }

    // The rows inside the border, each as the terminal shows it.
    fn boxed_rows(frame: &Buffer) -> Vec<String> {
        frame
            .content
            .chunks(frame.area.width.into())
            .filter_map(|row| {
                let row = emitted(row).map(Cell::symbol).collect::<String>();
                let row = row.trim().strip_prefix("│ ")?.strip_suffix('│')?;

                Some(row.trim_end().to_string())
            })
            .collect()
    }

    // The rows the title takes above the body.
    fn head(q: &Question) -> usize {
        if q.title.is_empty() { 0 } else { 2 }
    }

    // The rows between the title and the choices, laid out in a window with room for all of them.
    fn body_when_whole(q: &Question, checked: &[bool], at: usize, cols: u16) -> Vec<String> {
        let (lines, fits, view) = q.layout(checked, at, 0, usize::from(cols) - 4, 1000);
        let choice = if q.pick { "Continue" } else { "Allow" };
        let first = lines
            .iter()
            .position(|(_, line)| line.get(2..) == Some(choice))
            .unwrap();

        assert!(fits);
        assert_eq!(view, whole(q));

        lines[head(q)..first - 1]
            .iter()
            .map(|(_, line)| line.trim_end().to_string())
            .collect()
    }

    // The body rows of a frame, with the index its position line gives the first of them.
    fn body_shown(q: &Question, frame: &Buffer) -> Option<(usize, Vec<String>)> {
        let shown = boxed_rows(frame);
        let end = shown.iter().position(|row| row.starts_with("Rows "))?;
        let from: usize = shown[end][5..].split_once('-').unwrap().0.parse().unwrap();

        Some((from - 1, shown[head(q)..end].to_vec()))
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
        let (frame, ..) = ask.render(&[], 0, 0, false, Duration::from_secs(11), (80, 24));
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

        let (frame, ..) = ask.render(&[], 2, 0, true, Duration::from_secs(10), (80, 24));

        assert!((x..x + 15).all(|x| style(&frame, x, 9) == cell(URGENT)));
        assert!((x..x + 6).all(|x| style(&frame, x, 7) == cell(RED.add_modifier(Modifier::BOLD))));
        assert_eq!(rows(&frame)[usize::from(top) + 10], framed(""));

        let (frame, ..) = ask.render(&[], 1, 0, true, Duration::from_secs(10), (80, 24));

        assert!(
            (x..x + 8).all(|x| style(&frame, x, 6) == cell(YELLOW.add_modifier(Modifier::BOLD)))
        );

        let hostile = Question {
            title: "a\x1b[0mb",
            ..question(false, "w\x1b[0m", "c\x1b[0md")
        };
        let (frame, fits, _) = hostile.render(&[], 0, 0, false, Duration::from_secs(5), (80, 24));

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
            let (frame, fits, _) = ask.render(&[], 0, 0, false, Duration::from_secs(5), (80, 24));

            assert!(layout(&ask, &[], 0, 76, 22).1);
            assert!(!fits);
            assert!(rows(&frame).iter().any(|row| row.trim_start() == TOO_SMALL));
        }

        let ordinary = question(false, "好 é e\u{301} 😀 👍🏽", "ls 好 é e\u{301} 😀 👍🏽");

        assert!(
            ordinary
                .render(&[], 1, 0, true, Duration::from_secs(5), (80, 24))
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
        let mut next = random(1);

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
                let (frame, fits, _) =
                    ask.render(&[], at, 0, armed, Duration::from_secs(5), (cols, rows));
                let painted = paint(&frame);

                assert!(!painted.contains("48;5;"));

                if !fits {
                    continue;
                }

                let (mut lines, ..) =
                    ask.layout(&[], at, 0, usize::from(cols - 4), usize::from(rows - 2));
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
                let (frame, fits, _) = ask.render(&[true; 2], 0, 0, true, Duration::ZERO, size);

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
            let (frame, fits, _) = ask.render(&[], 0, 0, armed, left, (80, 24));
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
        let (frame, fits, _) = question(false, "", &text).render(&[], 0, 0, true, left, (80, 24));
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
        let small = q.render(&[], 0, 0, true, left, (narrow, 24)).0;

        assert!(
            rows(&small)
                .iter()
                .any(|row| row.trim_start() == "The window is too small to")
        );

        for (frame, fits) in [
            (q.screen(usize::MAX, true, left, (80, 24)).0, true),
            (small, false),
            (q.render(&[], 0, 0, true, left, (80, 5)).0, false),
            (shifted.render(&[], 0, 0, true, left, (80, 24)).0, false),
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
        let (frame, fits, _) = q.render(&[], 0, 0, true, left, (80, 24));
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
                let narrow = (u16::try_from(MIN_COLS + 3).unwrap(), 100);
                let (lines, fits) = layout(question, checked, 0, MIN_COLS, 100);
                let whole = lines.len() + TAIL;
                let drawn = |height: usize| {
                    let size = (
                        u16::try_from(MIN_COLS + 4).unwrap(),
                        u16::try_from(height + 2).unwrap(),
                    );
                    let (_, fits, view) = question.render(checked, 0, 0, armed, slowest, size);

                    (fits, view)
                };
                let View::Prompt { page: 0, .. } = drawn(whole).1 else {
                    panic!("the whole question scrolls");
                };
                let smallest = (0..=whole).find(|&height| drawn(height).0).unwrap();

                assert!(fits);
                assert!(
                    lines
                        .iter()
                        .all(|line| line.chars().map(cells).sum::<usize>() <= MIN_COLS)
                );
                assert!((smallest..=whole).all(|height| drawn(height).0));
                assert!(!question.render(checked, 0, 0, armed, slowest, narrow).1);

                if smallest < whole {
                    assert!(matches!(
                        drawn(smallest).1,
                        View::Prompt { page: MIN_PAGE, .. }
                    ));
                }

                assert_eq!(smallest < whole, question.text == long);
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
                let entry = match q.act(Key::Enter, at, true, whole(&q)) {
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
            let (frame, fits, _) = ask.render(&[], 0, 0, false, Duration::from_secs(5), (cols, 40));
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
        let mut next = random(7);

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

    // Pins how many of these frames show a whole question, and a digest of their bytes.
    #[test]
    fn frames_that_show_a_whole_question_keep_their_bytes() {
        let mut digest = 0xcbf2_9ce4_8422_2325_u64;
        let mut count = 0;
        let asked = question(false, "Window", "one ─\n» two 好\n\n> Allow");

        for q in shapes().into_iter().chain([asked]) {
            for context in ["", "session text"] {
                let q = Question {
                    context,
                    rows: q.rows.clone(),
                    ..question(q.pick, q.label, q.text)
                };
                let checked: Vec<bool> = (0..q.rows.len()).map(|row| row == 1).collect();
                let sizes = [28, 45, 80]
                    .into_iter()
                    .flat_map(|cols| (9..=26).map(move |rows| (cols, rows)));

                for (at, size) in (0..q.rows.len() + q.entries().len())
                    .flat_map(|at| sizes.clone().map(move |size| (at, size)))
                {
                    let armed = size.1 % 2 == 0;
                    let left = Duration::from_secs(10);
                    let (frame, fits, view) = q.render(&checked, at, 0, armed, left, size);

                    if !fits || view != whole(&q) {
                        continue;
                    }

                    count += 1;

                    for byte in paint(&frame).bytes() {
                        digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                    }
                }
            }
        }

        assert_eq!((count, digest), (1318, 0xac75_d248_6e4c_3fc8));
    }

    #[test]
    fn an_overflowing_frame_locks_the_choices_until_the_last_row() {
        let text = numbered(20);
        let left = Duration::from_secs(30);

        for (q, choices) in [
            (
                question(false, "Window", &text),
                &["Allow", "Window", "Deny"][..],
            ),
            (question(true, "", &text), &["Continue", "Cancel"]),
        ] {
            let checked = vec![true; q.rows.len()];
            let at = q.rows.len();
            let total = body_when_whole(&q, &checked, at, 80).len();
            let frame = |top| q.render(&checked, at, top, true, left, (80, 24));
            let View::Prompt { page, .. } = frame(0).2 else {
                panic!("no prompt");
            };
            let locked: Vec<String> = choices.iter().map(|label| format!("  {label}")).collect();

            for top in 0..=total - page {
                let (buffer, fits, view) = frame(top);
                let shown = boxed_rows(&buffer);
                let place = shown
                    .iter()
                    .position(|row| row.starts_with("Rows "))
                    .unwrap();
                let end = top == total - page;
                let below = &shown[place + 1..=place + choices.len()];
                let colours: Vec<_> = (0..24)
                    .filter(|&y| {
                        choices.iter().any(|label| {
                            rows(&buffer)[usize::from(y)].contains(&format!(" {label} "))
                        })
                    })
                    .map(|y| {
                        (0..80).any(|x| {
                            [GREEN.fg, YELLOW.fg, RED.fg].contains(&Some(buffer[(x, y)].fg))
                        })
                    })
                    .collect();

                assert!(fits);
                assert_eq!(q.answers(fits, view), end, "{top}");
                assert_eq!(colours.len(), choices.len());
                assert_eq!(colours.contains(&true), end, "{top}");

                if end {
                    assert_eq!(
                        shown[place],
                        format!("Rows {}-{total} of {total}.", top + 1)
                    );
                    assert_eq!(below[0], format!("> {}", choices[0]));
                    assert_eq!(below[1..], locked[1..]);
                } else {
                    assert_eq!(
                        shown[place],
                        format!(
                            "Rows {}-{} of {total}. Scroll to the end to answer.",
                            top + 1,
                            top + page
                        )
                    );
                    assert_eq!(below, locked);
                }
            }
        }
    }

    #[test]
    fn a_forged_choice_stays_behind_the_gutter_in_every_window() {
        let forged = "> Allow\n  Deny\nRows 29-41 of 41.\n│ > Allow\n".repeat(8);
        let q = question(false, "", &forged);
        let left = Duration::from_secs(30);

        for cols in [28, 45, 80] {
            let body = body_when_whole(&q, &[], 0, cols);

            for top in 0..body.len() {
                let (frame, fits, view) = q.render(&[], 0, top, true, left, (cols, 20));
                let (from, shown) = body_shown(&q, &frame).unwrap();
                let marked = boxed_rows(&frame)
                    .iter()
                    .filter(|row| row.starts_with('>'))
                    .count();

                assert!(fits);
                assert_eq!(shown, body[from..from + shown.len()]);
                assert!(shown.iter().all(|row| row.starts_with('|')));
                assert_eq!(marked, usize::from(q.answers(fits, view)));
            }
        }
    }

    #[test]
    fn the_page_is_the_same_at_every_position() {
        let left = Duration::from_secs(30);

        for count in [30, 98, 120] {
            let text = numbered(count);

            for (q, cols) in [question(false, "Window", &text), question(true, "", &text)]
                .iter()
                .flat_map(|q| [28, 45, 80].map(|cols| (q, cols)))
            {
                let checked = vec![true; q.rows.len()];
                let drawn = |top| {
                    let (frame, fits, view) = q.render(&checked, 0, top, true, left, (cols, 24));
                    let View::Prompt { page, .. } = view else {
                        panic!("no prompt");
                    };
                    let shown = body_shown(q, &frame).unwrap().1.len();

                    assert!(fits);
                    assert_eq!(shown, page);

                    (page, boxed_rows(&frame).len())
                };
                let first = drawn(0);

                assert!((1..count + 10).all(|top| drawn(top) == first), "{cols}");
            }
        }
    }

    #[test]
    fn every_checklist_row_is_reached_and_toggled_with_one_arrow_key() {
        let names: Vec<String> = (0..12)
            .map(|i| format!("/r/{i}/{}", "p".repeat(i % 4 * 60)))
            .collect();
        let text = numbered(9);
        let q = Question {
            rows: names.iter().map(|name| [name, "", ""]).collect(),
            ..question(true, "", &text)
        };
        let checked = vec![true; q.rows.len()];
        let left = Duration::from_secs(30);

        for (cols, rows) in [(28, 19), (45, 18), (80, 20)] {
            for (key, start) in [(Key::Down, 0), (Key::Up, usize::MAX)] {
                let mut at = q.rows.len();
                let mut top = start;
                let mut toggled = Vec::new();

                for _ in 0..300 {
                    let (_, fits, view) = q.render(&checked, at, top, true, left, (cols, rows));
                    let View::Prompt {
                        top: drawn, page, ..
                    } = view
                    else {
                        panic!("no prompt");
                    };

                    assert!(fits && page > 0);
                    top = drawn;

                    if let Some(Act::Toggle(row)) = q.act(Key::Space, at, fits, view)
                        && toggled.last() != Some(&row)
                    {
                        toggled.push(row);
                    }

                    match q.act(key, at, fits, view) {
                        Some(Act::Move(to)) => at = to,
                        Some(Act::Scroll(to)) => top = to,
                        act => panic!("{act:?}"),
                    }
                }

                if key == Key::Up {
                    toggled.reverse();
                }

                assert!(toggled.into_iter().eq(0..12), "{key:?} {cols}x{rows}");
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one property over random questions and keys, with the state of one conversation"
    )]
    #[test]
    fn an_answer_means_that_every_row_was_shown() {
        const KEYS: [Key; 12] = [
            Key::Down,
            Key::Down,
            Key::Down,
            Key::PageDown,
            Key::PageDown,
            Key::PageDown,
            Key::Up,
            Key::PageUp,
            Key::Space,
            Key::Enter,
            Key::Enter,
            Key::Tab,
        ];
        let mut next = random(11);
        let left = Duration::from_secs(30);
        let (mut scrolled, mut whole, mut refused) = (0, 0, 0);

        for _ in 0..200 {
            let mut text = |lines: usize, length: usize| {
                (0..next(lines))
                    .map(|_| {
                        let odd = if next(40) == 0 { "\u{17d8}" } else { "好" };

                        (0..next(length))
                            .map(|_| ["a", "b", " ", ">", "─", odd][next(6)])
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
            };
            let lines = text(30, 60).join("\n");
            let names = text(12, 90);
            let pick = next(2) == 0;
            let q = Question {
                title: ["", "T"][next(2)],
                context: "session text",
                rows: if pick {
                    names.iter().map(|name| [name, "new", "b"]).collect()
                } else {
                    Vec::new()
                },
                ..question(pick, ["", "Window"][next(2)], &lines)
            };
            let size = |next: &mut dyn FnMut(usize) -> usize| {
                ([28, 45, 80][next(3)], u16::try_from(14 + next(20)).unwrap())
            };
            let mut window = size(&mut next);
            let mut checked = vec![true; q.rows.len()];
            let (mut at, mut top, mut view) = (q.rows.len(), 0, View::UNSEEN);
            let mut painted = BTreeSet::new();

            for _ in 0..60 {
                if next(25) == 0 {
                    window = size(&mut next);
                    top = 0;
                    painted.clear();
                }

                let (frame, fits, drawn) = match view {
                    View::Prompt { .. } => q.render(&checked, at, top, true, left, window),
                    View::Screen { top, .. } => q.screen(top, true, left, window),
                };
                let body = body_when_whole(&q, &checked, at, window.0);
                let mut last_shown = false;

                view = drawn;

                if let View::Prompt {
                    top: drawn, page, ..
                } = view
                {
                    top = drawn;

                    if fits {
                        let (from, shown) = if page == 0 {
                            let shown = boxed_rows(&frame);
                            let head = head(&q);

                            (0, shown[head..head + body.len()].to_vec())
                        } else {
                            body_shown(&q, &frame).unwrap()
                        };
                        let end = from + shown.len();

                        assert_eq!(shown, body[from..end]);
                        painted.extend(from..end);
                        last_shown = end == body.len();
                    }
                }

                let key = KEYS[next(KEYS.len())];

                match q.act(key, at, fits, view) {
                    Some(Act::Move(to)) => at = to,
                    Some(Act::Scroll(to)) => top = to,
                    Some(Act::Toggle(row)) => checked[row] = !checked[row],
                    Some(Act::Show(next)) => view = next,
                    Some(Act::Disarm) | None => {}
                    Some(Act::Done | Act::Reply(_)) => {
                        assert!(last_shown, "{lines:?} {window:?}");
                        assert!(
                            painted.into_iter().eq(0..body.len()),
                            "{lines:?} {window:?}"
                        );

                        if matches!(view, View::Prompt { page: 0, .. }) {
                            whole += 1;
                        } else {
                            scrolled += 1;
                        }

                        break;
                    }
                }

                refused += usize::from(!fits);
            }
        }

        assert!(
            scrolled > 30 && whole > 30 && refused > 30,
            "{scrolled} {whole} {refused}"
        );
    }
}
