//! How the host services name a jail and quote its texts in a question.

use crate::terminal::MARK;

/// The most characters in a row of a question's text. With the mark, it is the widest row the
/// terminal prompt shows whole at 80 columns.
pub const WRAP: usize = 71;

/// ASCII `text` in rows that each begin with [`MARK`].
pub fn wrap(text: &str) -> String {
    text.as_bytes()
        .chunks(WRAP)
        .map(|row| format!("{MARK}{}", String::from_utf8_lossy(row)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The start of a sentence about the jail `unit`, which is the meta orchestrator of the task `meta`
/// if there is one.
pub fn name_jail(unit: &str, meta: Option<&str>) -> String {
    match meta {
        Some(id) => format!("Claude jail {unit}, the meta orchestrator of task {id},"),
        None => format!("Claude jail {unit}"),
    }
}
