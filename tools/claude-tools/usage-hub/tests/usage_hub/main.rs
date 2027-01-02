//! Black-box checks of the usage service: each test starts the binary on a state directory of
//! its own and drives it over HTTP.

mod access;
mod fixture;
mod limits;
mod metrics;
mod restart;
mod start;
mod store;
mod tasks;
mod uploads;
