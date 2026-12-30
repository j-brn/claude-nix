//! Black-box checks of the relay for git over SSH: each test starts its own filter with a
//! stub ssh, a fake upstream agent and the real `claude-git-ssh` in a fresh directory.

mod approvals;
mod fixture;
mod pushes;
mod reads;
