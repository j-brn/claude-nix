//! Black-box checks of both ends of the relay: each test starts the binary as the relay and as a
//! machine's service, with a TLS front like the public one between them and a container of its own.

mod container;
mod control;
mod fixture;
mod forwarding;
mod front;
mod start;
mod state;
mod streams;
mod tunnel;
