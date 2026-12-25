//! The meta session: the private tmux it runs in, its panel, and the meta orchestrator itself.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;
use std::{env, process};

use host_service::json_string;

use crate::config::Config;
use crate::files::meta_pane;
use crate::record::{meta_environment, remove_task_environment};
use crate::resolve::Repo;
use crate::tmux::{TMUX_TIMEOUT, tmux_output};

const TITLE_HOOK: &str = r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"task-status --title","timeout":5}]}]}}"#;

/// Runs this command again with `arguments` in a private tmux session; returns only when it
/// cannot.
pub(crate) fn wrap(
    config: &Config,
    runtime: &Path,
    arguments: Vec<OsString>,
) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| format!("own path: {e}"))?;
    let mut tail: Vec<OsString> = vec![exe.clone().into()];

    tail.extend(arguments);

    if let Some(arg) = tail
        .iter()
        .map(OsString::as_os_str)
        .chain([config.tmux.as_os_str()])
        .find(|arg| arg.as_encoded_bytes().ends_with(b";"))
    {
        return Err(format!(
            "{} ends in ;, which tmux reads as a command separator; launch with \
             CLAUDE_PROMPT=dialog.",
            json_string(&arg.to_string_lossy())
        ));
    }

    if let Some(path) = [&exe, &config.tmux]
        .into_iter()
        .find(|path| path.as_os_str().as_encoded_bytes().contains(&b'\''))
    {
        return Err(format!(
            "{} holds a ', which would end the quoted word in the F12 key binding's \
             command; launch with CLAUDE_PROMPT=dialog.",
            json_string(&path.to_string_lossy())
        ));
    }

    let error =
        host_service::private_tmux(&config.tmux, &config.tmux_conf, runtime, process::id())?
            .arg("--")
            .args(tail)
            .args([";", "set-option", "-F"])
            .args(host_service::CLAUDE_PANE)
            .args([";", "set-option", host_service::CLAUDE_NAME, "claude-meta"])
            // Only this session gets the launcher's strip and the view key, not the prompt
            // sessions beside it.
            .args([";", "set-option", "status", "on"])
            .args([";", "set-option", "mouse", "on"])
            .args([";", "set-option", "key-table", "meta"])
            .args([";", "set-option", "@claude-task"])
            .arg(&exe)
            .args([";", "set-option", "@tmux"])
            .arg(&config.tmux)
            .exec();

    eprintln!("claude-task: {}: {error}", config.tmux.display());
    process::exit(127);
}

/// Opens the panel beside the meta session and sets the task on that session, when there is one.
pub(crate) fn show_task(config: &Config, exe: &Path, id: &str) {
    if let Some((_, pane)) = meta_pane() {
        // The resize hook acts only once @task is set, so it cannot open a second panel.
        open_panel(&config.tmux, &pane, exe, id);

        // The F12 view key reads the task from here; a nameless start knows its id only now.
        let mut tmux = Command::new(&config.tmux);

        tmux.args(["set-option", "-t"])
            .arg(&pane)
            .args(["@task", id])
            .stderr(Stdio::null());

        if !host_service::wait(&mut tmux, Instant::now() + TMUX_TIMEOUT, 0)
            .is_some_and(|(status, _)| status.success())
        {
            eprintln!(
                "Warning: the task was not set on the meta session; F12 will not open the \
                 child view."
            );
        }
    }
}

// Opened only where Claude keeps enough columns, at the width jail-meta-tmux.conf resizes it to.
// -d leaves the Claude pane active, and the panel pane takes no input, so keys reach Claude. The
// call that opens the pane also names it in `@panel`, so F10 and a resize find it at once.
fn open_panel(tmux: &Path, pane: &OsStr, exe: &Path, id: &str) {
    let output = |command: &mut Command| tmux_output(command, 64).map(|out| out.trim().to_owned());
    let Some(width) = output(
        Command::new(tmux)
            .args(["display-message", "-p", "-t"])
            .arg(pane)
            .arg("#{window_width}"),
    )
    .and_then(|width| width.parse::<u32>().ok())
    .filter(|&width| width >= 120) else {
        return;
    };
    let size = (width.saturating_mul(30) / 100).clamp(36, 60).to_string();

    output(
        Command::new(tmux)
            .args(["split-window", "-h", "-f", "-d", "-l", &size, "-t"])
            .arg(pane)
            .arg("--")
            .arg(exe)
            .arg("panel")
            .arg("--tmux")
            .arg(tmux)
            .arg(id)
            .args([";", "select-pane", "-d", "-t", ":0.{right}"])
            .args([";", "set-option", "-F", "-t", ":0.{right}"])
            .args(["@panel", "#{pane_id}"]),
    );
}

/// The session that runs the meta orchestrator of a created task.
pub(crate) struct Meta<'a> {
    pub(crate) task_dir: &'a str,
    pub(crate) title: &'a str,
    pub(crate) repos: &'a [Repo],
    pub(crate) handoff: Option<&'a str>,
    /// The projects directory a discovery task may read.
    pub(crate) projects: Option<&'a str>,
}

impl Meta<'_> {
    /// Replaces this process with Claude and returns the reason when that fails.
    pub(crate) fn exec(&self, config: &Config) -> String {
        let repo_paths: Vec<&str> = self.repos.iter().map(|repo| repo.path.as_str()).collect();
        let mut path = OsString::from(&config.task_launch_bin);

        if let Some(inherited) = env::var_os("PATH").filter(|path| !path.is_empty()) {
            path.push(":");
            path.push(inherited);
        }

        let error = remove_task_environment(&mut Command::new(&config.claude))
            .envs(meta_environment(
                self.task_dir,
                &repo_paths,
                self.handoff,
                self.projects,
            ))
            .env("PATH", path)
            .env("PWD", self.task_dir)
            .current_dir(self.task_dir)
            .args(["--name", self.title, "--settings", TITLE_HOOK])
            .args(self.handoff.iter().map(|file| {
                format!(
                    "Read the handoff at {file} and plan the cross-repository task it describes."
                )
            }))
            .exec();

        format!("{}: {error}", config.claude)
    }
}
