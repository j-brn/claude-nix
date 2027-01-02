//! Black-box checks of `claude-jail` with fake system tools, a fake HOME and a checked `sleep` in
//! its own namespaces standing in for the jail; attaching to a real jail is left to the host smoke
//! test.

// The launcher configuration in `fixture` has more keys than json! expands at the default limit.
#![recursion_limit = "256"]

mod check;
mod config;
mod fixture;
mod github_mcp;
mod job;
mod launch;
mod mcp_servers;
mod mounts;
mod net;
mod preset;
mod push_grant;
mod repository;
mod root;
mod session;
mod task_binds;
mod task_role;
mod wrap;
