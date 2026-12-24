//! Black-box checks of the host broker and its client: each test starts its own
//! broker with a fake zenity in a fresh directory and talks to it over the socket.

mod exec;
mod fixture;
mod prompt;
mod request;
mod writable;
