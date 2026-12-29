//! Black-box checks of the SSH agent filter: each test starts its own filter
//! with a fake zenity and a fake upstream agent in a fresh directory.

mod fixture;
mod lifecycle;
mod listing;
mod prompt;
mod signing;
mod unlocking;
