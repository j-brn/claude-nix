//! The start of a child: its launch record and its tmux session.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::{fs, io};

use super::checks::Launch;
use crate::files::{display_path, replace};
use crate::launcher::Launcher;
use crate::record::{Record, environment};
use crate::tmux::run_socket;

impl Launcher {
    fn write_record(&self, launch: &Launch, path: &Path) -> io::Result<()> {
        let Launch {
            repo, brief_path, ..
        } = launch;
        let members = self.members();
        let named: Vec<&str> = members.iter().map(|r| r.path.as_str()).collect();
        let out = self.out_dir(&launch.session());
        let record = Record {
            task: self.task.clone(),
            name: self.given_name(),
            slug: repo.slug.clone(),
            line: launch.line.map(String::from),
            repository: repo.path.clone(),
            brief: brief_path.clone(),
            claude: self.claude.clone(),
            environment: environment(
                &self.task_path(""),
                &out,
                brief_path,
                &repo.path,
                &named,
                &self.inherited,
                launch.preset,
            ),
        };
        let mut text = serde_json::to_vec(&record)?;

        text.push(b'\n');
        replace(path, &text)
    }

    pub(super) fn start(&self, launch: &Launch) -> Result<(), &'static str> {
        let session = launch.session();
        let record = self.run.join(format!("{session}.json"));

        if let Err(e) = self.write_record(launch, &record) {
            self.note("error", &format!("{}: {e}", record.display()));
            return Err("could not write the launch record");
        }

        // Passed without a meta session too, since the child may live on into a launcher that has one.
        let mut display = OsString::from("CLAUDE_PROMPT_DISPLAY=");

        display.push(display_path(&self.run));

        // The view of the previous child does not count for this one, and usually there is none.
        let _ = fs::remove_file(format!("{}/view", self.out_dir(&session)));

        let status = Command::new(&self.tmux)
            .arg("-S")
            .arg(run_socket(&self.run))
            .arg("-f")
            .arg(&self.child_tmux_conf)
            .args(["new-session", "-d", "-s", &session, "-x", "200", "-y", "50"])
            .args(["-e", "CLAUDE_JAIL_TMUX=1", "-e"])
            .arg(host_service::launch_dir(Path::new(&launch.repo.path)))
            .arg("-e")
            .arg(display)
            .args(["-e", &format!("CLAUDE_PROMPT_ORIGIN={session}")])
            .arg("--")
            .arg(&self.claude_task)
            .arg("child")
            .arg(&record)
            .args([";", "set-option", "-F", "-t", &format!("={session}:")])
            .args(host_service::CLAUDE_PANE)
            .args([";", "set", "-t", &format!("={session}:"), "prefix", "C-b"])
            .args([
                ";",
                "set-option",
                "-t",
                &format!("={session}:"),
                "mouse",
                "on",
            ])
            // new-session -c would expand formats in the path.
            .current_dir(&launch.repo.path)
            .env_remove("CLAUDE_JAIL_TMUX")
            .stdin(Stdio::null())
            .status();

        match status {
            Ok(status) if status.success() => Ok(()),
            failed => {
                let detail = failed.map_or_else(|e| e.to_string(), |status| status.to_string());

                self.note("error", &format!("tmux slug={session}: {detail}"));
                Err("tmux failed")
            }
        }
    }
}
