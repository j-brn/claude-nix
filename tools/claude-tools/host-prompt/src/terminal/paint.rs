//! The bytes that draw a frame on the terminal.

use ratatui_core::buffer::{Buffer, Cell, CellWidth};
use ratatui_core::style::{Color, Modifier, Style};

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
pub(super) fn emitted(row: &[Cell]) -> impl Iterator<Item = &Cell> {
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
