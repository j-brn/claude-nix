//! Black-box checks of the agent-sweep worker under a fresh ROOT per test, fed a process scan
//! on stdin. The wrapper's host scan is checked by the `agent-sweep` Nix package.

mod build_output;
mod cargo_targets;
mod checks;
mod fixture;
mod jobs;
mod settings;
mod tree;
mod worktrees;
