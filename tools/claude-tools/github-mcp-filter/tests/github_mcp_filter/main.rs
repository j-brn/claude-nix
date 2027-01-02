//! Black-box checks of the GitHub filter: each test starts its own filter and plays the session,
//! GitHub's MCP server and the proxy around it.

mod calls;
mod client;
mod fixture;
mod grants;
mod list;
mod messages;
mod service;
mod wait;
mod writes;
