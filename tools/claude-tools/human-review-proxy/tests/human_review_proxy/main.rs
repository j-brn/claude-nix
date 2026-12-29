//! Black-box checks of the human review proxy: each test starts its own proxy with a fake
//! `node` script, which announces a fake difit served by the test process itself.

mod access;
mod difit;
mod fixture;
mod forwarding;
mod outcome;
mod public;
