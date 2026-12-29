//! The programs under test, the names their tests use and the variables they must not inherit.

pub(crate) const CLAUDE_TASK: &str = env!("CARGO_BIN_EXE_claude-task");
pub(crate) const TASK_LAUNCH: &str = env!("CARGO_BIN_EXE_task-launch");
pub(crate) const TASK_STATUS: &str = env!("CARGO_BIN_EXE_task-status");
pub(crate) const CHILD_BINARY: &str = "/store/bin/claude-task";
pub(crate) const CLAUDE_LAUNCHER: &str = "/store/bin/claude";
pub(crate) const TASK: &str = "demo";
pub(crate) const GENERATED: &str = "task-1211-1030";
pub(crate) const TMUX_CONF: &str = "/store/jail-tmux.conf";
pub(crate) const CHILD_TMUX_CONF: &str = "/store/jail-task-tmux.conf";

/// Variables of the test runner's own session that decide where prompts show.
pub(crate) const PROMPT_ENV: [&str; 6] = [
    "CLAUDE_JAIL_TMUX",
    "CLAUDE_PROMPT",
    "TMUX",
    "TMUX_PANE",
    "CLAUDE_PROMPT_DISPLAY",
    "CLAUDE_PROMPT_ORIGIN",
];

/// The settings of a launcher that its child sessions take over.
pub(crate) const INHERITED_SETTINGS: [&str; 6] = [
    "CLAUDE_SSH_AGENT",
    "CLAUDE_SSH_FETCH",
    "CLAUDE_REVIEW",
    "CLAUDE_GPU",
    "CLAUDE_GATEWAY",
    "CLAUDE_PRESET",
];

/// Variables a caller of `start` or `child` may have from a task of its own.
pub(crate) const INHERITED_TASK_ENV: [(&str, &str); 7] = [
    ("CLAUDE_TASK_X", "1"),
    ("CLAUDE_TASK_PROJECTS", "/"),
    ("CLAUDE_BIND_X", "1"),
    ("CLAUDE_HANDOFF_X", "1"),
    ("CLAUDE_TASK_ROLE", "child"),
    ("CLAUDE_BIND_RW", "/"),
    ("CLAUDE_HANDOFF_FILE", "/etc/passwd"),
];
