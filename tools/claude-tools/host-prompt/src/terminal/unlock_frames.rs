//! The frames of the password field, the run of the unlock program and an ended request, and the rows
//! that an unlock question has beside those of any other.

use std::iter;
use std::time::Duration;

use ratatui_core::buffer::Buffer;
use ratatui_core::style::Style;

use super::field::Field;
use super::render::{BLUE, BOLD, MIN_COLS, TITLE, URGENT, countdown, draw, finish, unruled};
use super::text::{push, wrap};
use super::wire::Question;

const FIELD_COLS: usize = 32;
pub(super) const NOTICE: &str = "Type the password only when your phrase is shown above.";
const FIELD_HINT: &str = "Enter unlocks, Ctrl-U clears, Esc denies.";
pub(super) const RUNNING: &str = "Unlocking…";
pub(super) const WRONG: &str = "Wrong password.";
pub(super) const DENIED: &str = "Denied.";
pub(super) const ENDED: &str = "This request has ended. Nothing you type is used.";
pub(super) const FIELD_ENDED: &str =
    "This request has ended. Nothing you type is used. Esc closes.";

type Line = (Style, String);

impl Question<'_> {
    /// The rows that tell the user that this is the real unlock screen; none for other questions.
    pub(super) fn identity(&self, cols: usize) -> Vec<Line> {
        let mut lines = Vec::new();

        if let Some(unlock) = &self.unlock {
            push(&mut lines, cols, BOLD, "Your phrase: ", "", unlock.phrase);
            push(&mut lines, cols, Style::new(), "", "", NOTICE);
            lines.push((Style::new(), String::new()));
        }

        lines
    }

    /// The rows that say how the unlock program failed; none before it did.
    pub(super) fn failure(&self, cols: usize) -> Vec<Line> {
        let mut lines = Vec::new();

        if let Some(status) = self.unlock.as_ref().and_then(|unlock| unlock.failed) {
            let text = format!("The unlock program failed (status {status}).");

            push(&mut lines, cols, URGENT, "", "", &text);
        }

        lines
    }

    pub(super) fn head(&self, cols: usize) -> Vec<Line> {
        let mut lines = Vec::new();

        if !self.title.is_empty() {
            push(&mut lines, cols, TITLE, "", "", self.title);
            lines.push((Style::new(), String::new()));
        }

        lines
    }

    // The frame with `rest` below the phrase, and the cell where `rest` starts. The question's text
    // was read before, so it goes first when the window is too small, and the blank rows next.
    fn below(
        &self,
        rest: &[Line],
        tail: &[Line],
        size: (u16, u16),
    ) -> (Buffer, Option<(u16, u16)>) {
        let cols = usize::from(size.0.saturating_sub(4));
        let mut head = self.head(cols);

        head.extend(self.identity(cols));

        let mut full = head.clone();

        full.extend(self.body(&[], 0, cols).0);
        full.push((Style::new(), String::new()));

        let mut dense = head.clone();

        dense.retain(|(_, line)| !line.is_empty());

        let mut frame = (Buffer::default(), None);

        for mut lines in [full, head, dense] {
            unruled(&mut lines);

            let above = lines.len();

            lines.extend_from_slice(rest);
            frame = finish(lines, cols >= MIN_COLS, tail, size, true);

            if let Some((x, y)) = frame.1 {
                // Below the window's height, so it fits.
                frame.1 = Some((x, y + above as u16));
                break;
            }
        }

        frame
    }

    pub(super) fn field(
        &self,
        field: &Field,
        wrong: bool,
        left: Duration,
        size: (u16, u16),
    ) -> (Buffer, bool) {
        let cols = usize::from(size.0.saturating_sub(4));
        let inner = FIELD_COLS.min(cols).saturating_sub(4);
        let message = if wrong { WRONG } else { field.message() };
        let edge = format!("+{}+", "-".repeat(inner + 2));
        let mask = format!("| {:<inner$} |", "*".repeat(field.count().min(inner)));
        let mut rest = vec![
            (Style::new(), "Master password".to_string()),
            (BLUE, edge.clone()),
            (Style::new(), mask),
            (BLUE, edge),
        ];

        if !message.is_empty() {
            push(&mut rest, cols, URGENT, "", "", message);
        }

        push(&mut rest, cols, Style::new(), "", "", FIELD_HINT);

        let (mut frame, at) = self.below(&rest, &[countdown(left, Style::new())], size);

        // Drawn over ASCII, since the layout takes any other character for two cells wide.
        if let Some((x, y)) = at {
            let rule = "─".repeat(inner + 2);
            // At most FIELD_COLS.
            let right = x + (inner + 3) as u16;

            frame.set_string(x, y + 1, format!("┌{rule}┐"), BLUE);
            frame.set_string(x, y + 2, "│", BLUE);
            frame.set_string(right, y + 2, "│", BLUE);
            frame.set_string(x, y + 3, format!("└{rule}┘"), BLUE);
        }

        (frame, at.is_some())
    }

    pub(super) fn running(&self, size: (u16, u16)) -> Buffer {
        let (frame, at) = self.below(&[(BOLD, RUNNING.to_string())], &[], size);

        at.map_or_else(|| bare(RUNNING, size), |_| frame)
    }

    /// The title and `text` alone, for a question that takes no more keys.
    pub(super) fn note(&self, text: &str, size: (u16, u16)) -> Buffer {
        let cols = usize::from(size.0.saturating_sub(4));
        let mut lines = self.head(cols);

        unruled(&mut lines);
        push(&mut lines, cols, BOLD, "", "", text);

        let (frame, at) = finish(lines, cols >= MIN_COLS, &[], size, true);

        at.map_or_else(|| bare(text, size), |_| frame)
    }
}

fn bare(text: &str, (cols, rows): (u16, u16)) -> Buffer {
    let lines: Vec<Line> = wrap(text, cols.into())
        .into_iter()
        .zip(iter::repeat(BOLD))
        .map(|(line, style)| (style, line))
        .collect();

    draw(&lines, cols, rows).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::fixture::{numbered, question};
    use crate::terminal::input::View;
    use crate::terminal::render::MARK;
    use crate::terminal::wire::Unlock;

    const PHRASE: &str = "blue heron 42";
    const LEFT: Duration = Duration::from_secs(30);

    fn locked<'a>(phrase: &'a str, text: &'a str, failed: Option<i32>) -> Question<'a> {
        Question {
            title: "Vault locked",
            unlock: Some(Unlock {
                program: "/bin/unlock",
                phrase,
                failed,
            }),
            ..question(false, "", text)
        }
    }

    fn rows(frame: &Buffer) -> Vec<String> {
        frame
            .content
            .chunks(frame.area.width.into())
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .map(|row| row.trim_matches([' ', '│']).to_string())
            .filter(|row| !row.is_empty())
            .collect()
    }

    // The rows of the choice, scrolled to `top`, and whether it can be answered.
    fn choice(q: &Question, top: usize, size: (u16, u16)) -> (Vec<String>, bool) {
        let (frame, fits, view) = q.render(&[], 0, top, true, LEFT, size);

        (rows(&frame), q.answers(fits, view))
    }

    #[test]
    fn the_choice_shows_the_phrase_the_warning_and_the_failure() {
        let text = format!("The jail asks for the SSH keys.\n{MARK}git push");
        let q = locked(PHRASE, &text, Some(1));
        let (rows, answers) = choice(&q, 0, (80, 24));

        assert!(answers);
        assert_eq!(
            rows[1..9],
            [
                "Vault locked",
                "Your phrase: blue heron 42",
                NOTICE,
                "| The jail asks for the SSH keys.",
                "| » git push",
                "The unlock program failed (status 1).",
                "> Unlock",
                "Deny",
            ]
        );
        assert!(rows[9].starts_with("Up/Down move, Enter confirms"));
    }

    #[test]
    fn a_small_window_pages_the_text_of_the_choice() {
        let text = numbered(9);
        let q = locked(PHRASE, &text, None);
        let (rows, answers) = choice(&q, 0, (40, 15));

        assert!(!answers);
        assert_eq!(
            rows[1..12],
            [
                "Vault locked",
                "Your phrase: blue heron 42",
                "Type the password only when your phr",
                "ase is shown above.",
                "| line 1",
                "| line 2",
                "| line 3",
                "Rows 1-3 of 9. Scroll to the end to",
                "answer.",
                "Unlock",
                "Deny",
            ]
        );

        let (rows, answers) = choice(&q, 6, (40, 15));

        assert!(answers);
        assert!(rows.contains(&"| line 9".to_string()) && rows.contains(&"> Unlock".to_string()));

        let failed = locked(PHRASE, &text, Some(1));
        let (rows, answers) = choice(&failed, 8, (40, 15));

        assert!(answers);
        assert!(rows.contains(&"| line 9".to_string()) && rows.contains(&"> Unlock".to_string()));
    }

    #[test]
    fn nothing_can_be_answered_without_the_whole_phrase_and_warning() {
        let longest = "0123456789".repeat(20);
        let text = numbered(9);

        for phrase in [PHRASE, &longest] {
            let q = locked(phrase, &text, Some(1));
            let field = Field::new(std::time::Instant::now());
            let head = format!("Your phrase: {phrase}{NOTICE}").replace(' ', "");
            let mut fitted = 0;

            for (cols, rows_) in (20..90).flat_map(|cols| (4..30).map(move |rows| (cols, rows))) {
                let size = (cols, rows_);
                let shows = |frame: &Buffer| rows(frame).concat().replace(' ', "").contains(&head);
                let (frame, fits, view) = q.render(&[], 0, 100, true, LEFT, size);

                if fits {
                    fitted += 1;
                    assert!(shows(&frame), "{size:?}");
                    assert!(q.answers(fits, view), "{size:?}");
                    assert!(matches!(view, View::Prompt { .. }));
                }

                let (frame, fits) = q.field(&field, false, LEFT, size);

                assert!(!fits || shows(&frame), "{size:?}");
            }

            assert!(fitted > 0);
        }

        assert!(choice(&locked(&longest, &text, None), 9, (80, 24)).1);
        assert!(!choice(&locked(&longest, &text, None), 9, (40, 15)).1);
    }

    #[test]
    fn a_tiny_window_still_shows_what_goes_on() {
        let q = locked(PHRASE, "text", None);

        assert_eq!(rows(&q.running((20, 3))), [RUNNING]);
        assert_eq!(
            rows(&q.note(ENDED, (30, 4))),
            ["This request has ended. Nothin", "g you type is used."]
        );
        assert_eq!(rows(&q.note(DENIED, (12, 1))), [DENIED]);
    }
}
