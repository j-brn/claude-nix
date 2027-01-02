//! Black-box checks of the host broker and its client: each test starts its own
//! broker with a fake zenity in a fresh directory and talks to it over the socket. Those in
//! `terminal` show its prompts on a real tmux server of their own.

mod attended;
mod cwd;
mod exec;
mod fixture;
mod grant;
mod job;
mod prompt;
mod request;
mod terminal;
mod unlock;
mod writable;
