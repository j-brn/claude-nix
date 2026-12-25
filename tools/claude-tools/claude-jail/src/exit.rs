//! How the launcher and the jail's first command stop: a failure exits with 1, a refusal with 2.

use std::process;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set where the caller is a program that takes any error from stderr, as for a job.
pub(crate) static FATAL_IS_FAILURE: AtomicBool = AtomicBool::new(false);

pub(crate) fn fail(message: &str) -> ! {
    eprintln!("claude-jail: {message}");
    process::exit(1);
}

pub(crate) fn fatal(message: &str) -> ! {
    if FATAL_IS_FAILURE.load(Ordering::Relaxed) {
        fail(message);
    }

    println!("Fatal: {message}");
    process::exit(2);
}
