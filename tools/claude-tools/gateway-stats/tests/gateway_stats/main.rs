//! Black-box checks of the statistics: each test runs the program on a state directory of its own,
//! and those of the sync against the real service or one that misbehaves.

mod fixture;
mod rollup;
mod sync;
mod sync_faults;
mod table;
mod tasks;
