//! Black-box checks of the design review server: each test starts the binary on a data
//! directory of its own and drives it over HTTP and through `design-review-server ctl`.

mod access;
mod ctl;
mod fixture;
mod hosts;
mod public;
mod publish;
mod settings;
mod verdict;
