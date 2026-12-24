//! Black-box checks of the IDE MCP filter: each test starts its own filter in front of
//! a fake IDE MCP server, with its own project tree.

mod cli;
mod fixture;
mod http;
mod messages;
mod paths;
mod tools;
