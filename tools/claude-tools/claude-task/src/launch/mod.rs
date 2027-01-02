//! A launch request: its checks, its confirmation and the start of each child.

mod bind_entries;
mod checks;
mod confirm;
mod grant;
mod session;
mod steps;

pub(crate) use grant::Grants;
