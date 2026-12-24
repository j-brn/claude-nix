//! How the launcher and the jail's first command stop: a failure exits with 1, a refusal with 2.

use std::process;

pub(crate) fn fail(message: &str) -> ! {
    eprintln!("claude-jail: {message}");
    process::exit(1);
}

pub(crate) fn fatal(message: &str) -> ! {
    println!("Fatal: {message}");
    process::exit(2);
}
