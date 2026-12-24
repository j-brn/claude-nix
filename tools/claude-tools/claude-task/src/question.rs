//! The question the user answers on the terminal before a task is started or deleted.

use std::io::{self, Write};

/// Whether the user answers `question` with yes.
pub(crate) fn confirmed(question: &str) -> bool {
    print!("{question}");
    // A failed flush only loses the prompt text.
    let _ = io::stdout().flush();

    let mut answer = String::new();
    // A failed read leaves the answer empty, which counts as No.
    let _ = io::stdin().read_line(&mut answer);

    matches!(
        answer.strip_suffix('\n').unwrap_or(&answer),
        "y" | "Y" | "yes"
    )
}
