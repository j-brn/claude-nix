//! The launcher process: its arguments, the wait for its socket, its run and its answers.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::num::NonZeroU32;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{fs, io, os, process, thread};

use clap::Args;
use host_prompt::Prompt;
use host_service::{Server, json_string, task};
use nix::sys::prctl::set_pdeathsig;
use nix::sys::signal::Signal;
use nix::sys::socket::getsockopt;
use nix::sys::socket::sockopt::PeerCredentials;

use crate::config::Config;
use crate::files::{env_dir, lock, meta_pane, run_root, write_display};
use crate::launcher::Launcher;
use crate::list::task_title;
use crate::record::{Inherited, remove_task_environment};
use crate::request::{Refused, Reply, Request, check_task, parse, status_line};
use crate::resolve::{Repo, canonical, recorded_members, repositories, task_root};

const MAX_CONNECTIONS: usize = 16;
const MAX_REQUEST: usize = 4096;

static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Args)]
pub(crate) struct Serve {
    #[arg(long)]
    zenity: PathBuf,
    /// Seconds before an unanswered prompt is denied.
    #[arg(long, value_name = "SECONDS")]
    prompt_timeout: NonZeroU32,
    #[arg(long)]
    tmux: PathBuf,
    #[arg(long)]
    child_tmux_conf: PathBuf,
    #[arg(long)]
    systemctl: PathBuf,
    /// The regular `claude` launcher each child session runs.
    #[arg(long)]
    claude: String,
    /// The binary each child's tmux session runs as `<claude-task> child <record>`.
    #[arg(long)]
    claude_task: PathBuf,
    #[arg(long)]
    projects_dir: PathBuf,
    #[arg(long)]
    task_root: PathBuf,
    #[arg(long)]
    runtime_dir: PathBuf,
    /// Seconds to wait for a started child's jail unit.
    #[arg(long, value_name = "SECONDS")]
    start_timeout: NonZeroU32,
    /// Seconds between two draws of the strip and the panel that no signal asks for.
    #[arg(long, value_name = "SECONDS", default_value = "2")]
    draw_interval: NonZeroU32,
    /// The process the launcher dies with; it exits at once when that is not its parent.
    #[arg(long, value_name = "PID")]
    parent: u32,
    task: String,
    /// The repositories the task may start child sessions in; without any the
    /// members recorded in `<task>.state/repos` and any repository confirmed in a prompt.
    repos: Vec<String>,
}

/// The created task a launcher is started for.
pub(crate) struct ServedTask<'a> {
    pub(crate) root: &'a str,
    pub(crate) id: &'a str,
    pub(crate) repos: &'a [Repo],
}

/// Starts the launcher of `task` through `exe`, this command, and waits until it listens.
pub(crate) fn start_launcher(
    config: &Config,
    exe: &Path,
    runtime: &Path,
    task: &ServedTask,
) -> Result<(), String> {
    let mut command = Command::new(&config.systemd_cat);
    let mut serve = remove_task_environment(&mut command)
        .args(["-t", "claude-task"])
        .arg(exe)
        .arg("serve")
        .arg("--zenity")
        .arg(&config.zenity)
        .arg("--prompt-timeout")
        .arg(config.prompt_timeout.to_string())
        .arg("--tmux")
        .arg(&config.tmux)
        .arg("--child-tmux-conf")
        .arg(&config.child_tmux_conf)
        .arg("--systemctl")
        .arg(&config.systemctl)
        .arg("--claude")
        .arg(&config.claude)
        .arg("--claude-task")
        .arg(exe)
        .arg("--projects-dir")
        .arg(&config.projects_dir)
        .arg("--task-root")
        .arg(task.root)
        .arg("--runtime-dir")
        .arg(run_root(runtime))
        .arg("--start-timeout")
        .arg(config.start_timeout.to_string())
        .arg("--parent")
        .arg(process::id().to_string())
        .arg(task.id)
        .args(task.repos.iter().map(|repo| &repo.path))
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", config.systemd_cat.display()))?;
    let sock = format!("{}/{}.sock", task.root, task.id);
    let deadline = Instant::now() + Duration::from_secs(config.launcher_timeout.get().into());

    // A concurrent start's launcher may own the socket; only this one's pid counts.
    while !UnixStream::connect(&sock).is_ok_and(|conn| {
        getsockopt(&conn, PeerCredentials)
            .is_ok_and(|peer| u32::try_from(peer.pid()) == Ok(serve.id()))
    }) {
        if !matches!(serve.try_wait(), Ok(None)) || Instant::now() >= deadline {
            return Err("the launcher did not start; see journalctl --user -t claude-task".into());
        }
        thread::sleep(Duration::from_millis(50));
    }

    Ok(())
}

impl Launcher {
    fn new(args: Serve) -> Result<Self, String> {
        check_task(&args.task)?;

        let home = env_dir("HOME")?;

        Ok(Self {
            run: args.runtime_dir.join(&args.task),
            task: args.task,
            discovery: args.repos.is_empty(),
            repos: Mutex::new(repositories(args.repos)?),
            root: task_root(&args.task_root)?,
            claude_json: home.join(".claude.json"),
            home,
            projects: canonical(&args.projects_dir)?,
            tmux: args.tmux.clone(),
            child_tmux_conf: args.child_tmux_conf,
            systemctl: args.systemctl,
            claude: args.claude,
            claude_task: args.claude_task,
            start_timeout: Duration::from_secs(args.start_timeout.get().into()),
            draw_interval: Duration::from_secs(args.draw_interval.get().into()),
            inherited: Inherited::from_env(),
            prompt: Prompt::new(args.zenity, args.prompt_timeout.get()).with_tmux(Some(args.tmux)),
            strip: None,
            screens: Mutex::default(),
            nudges: Mutex::default(),
            grants: Mutex::default(),
        })
    }
}

pub(crate) fn run(args: Serve) -> Result<(), String> {
    set_pdeathsig(Signal::SIGTERM).map_err(|e| format!("parent-death signal: {e}"))?;

    // The parent may have exited before prctl, when no signal would come.
    if os::unix::process::parent_id() != args.parent {
        return Err(format!("the parent is not process {}", args.parent));
    }

    let mut launcher = Launcher::new(args)?;
    // Taken before listen, which would delete a live launcher's socket.
    let _lock = lock(
        &launcher.task_path(".state/lock"),
        &task_title(Path::new(&launcher.root), &launcher.task),
    )?;
    let marker = launcher.task_path(".state/clearing");

    // Left by an interrupted clear, it would keep the running task finished.
    if let Err(e) = fs::remove_file(&marker)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(format!("{marker}: {e}"));
    }

    if launcher.discovery {
        launcher.repos = Mutex::new(recorded_members(&launcher.task_path(".state/repos"))?);
    }

    let meta = meta_pane();

    // Written under the lock, so a launcher that is about to exit cannot take the children's prompts.
    write_display(&launcher.run, meta.as_ref())?;
    launcher.strip = meta.as_ref().map(|_| Mutex::new(launcher.snapshot()));

    let launcher: &'static Launcher = Box::leak(Box::new(launcher));
    let sock = PathBuf::from(launcher.task_path(".sock"));

    if let Some((_, pane)) = meta {
        let (wake, signals) = mpsc::channel();

        host_service::spawn(move || launcher.redraws(&wake))
            .map_err(|e| format!("redraw thread: {e}"))?;
        host_service::spawn(move || launcher.draw(&pane, &signals))
            .map_err(|e| format!("strip thread: {e}"))?;
    }

    serve(launcher, &sock).map_err(|e| format!("{}: {e}", sock.display()))
}

fn serve(launcher: &'static Launcher, listen: &Path) -> io::Result<()> {
    let (listener, mut wake) = host_service::listen(listen)?;

    host_service::accept(launcher, listener, MAX_CONNECTIONS)?;
    wake.read_exact(&mut [0; 1])?;

    host_service::remove_socket(listen)
}

impl Launcher {
    fn report(&self, reply: Reply) -> Reply {
        for repo in &reply.started {
            self.note("started", &format!("repo={}", json_string(repo)));
        }
        for Refused { repo, reason } in &reply.refused {
            self.note(
                "refused",
                &format!("repo={} reason={}", json_string(repo), json_string(reason)),
            );
        }

        reply
    }

    fn invalid(&self, reason: &'static str, line: &[u8]) -> Reply {
        let head: String = String::from_utf8_lossy(line).chars().take(200).collect();

        self.note(
            "invalid",
            &format!(
                "reason={} request={}",
                json_string(reason),
                json_string(&head)
            ),
        );

        Reply::unattributed(reason)
    }

    fn answer(&self, conn: &UnixStream) -> Option<String> {
        conn.set_read_timeout(Some(Duration::from_secs(10))).ok()?;

        let mut line = Vec::new();

        BufReader::new(conn)
            .take(MAX_REQUEST as u64 + 1)
            .read_until(b'\n', &mut line)
            .ok()?;

        // `start` connects without writing to see whether the launcher is up.
        if line.is_empty() {
            return None;
        }

        let request = if line.len() > MAX_REQUEST {
            Err("request too long")
        } else if !line.ends_with(b"\n") {
            Err("malformed request")
        } else {
            parse(&line)
        };
        if let Ok(Request::Status(_)) = request {
            let rows = self.strip.as_ref().map_or_else(
                || self.snapshot(),
                |last| {
                    last.lock()
                        .expect("no thread panics holding the strip")
                        .clone()
                },
            );

            return Some(status_line(rows, self.given_name()));
        }

        // At any time, since it also cancels the prompt an open request waits for.
        if let Ok(Request::Revoke(_)) = request {
            return Some(self.revoke().line());
        }

        let Some(_busy) = Busy::take() else {
            self.note("refused", "reason=\"busy\"");
            return Some(Reply::unattributed("busy").line());
        };

        Some(
            match request {
                Ok(Request::Launch(entries)) => self.report(self.launch(conn, &entries)),
                Ok(Request::Name(name)) => self.name(&name),
                Ok(Request::Nudge(session)) => self.nudge(&session),
                Ok(Request::Grant(request)) => self.grant(conn, request),
                Ok(Request::Status(_) | Request::Revoke(_)) => {
                    unreachable!("a status request and a revoke are answered above")
                }
                Err(reason) => self.invalid(reason, &line),
            }
            .line(),
        )
    }

    fn name(&self, name: &str) -> Reply {
        let refused = |reason| {
            self.note(
                "refused",
                &format!("name={} reason={}", json_string(name), json_string(reason)),
            );
            Reply::unattributed(reason)
        };

        if !task::is_given_name(name.as_bytes()) {
            return refused("invalid name");
        }

        if !task::is_generated(self.task.as_bytes()) {
            return refused("not a generated task id");
        }

        // The caller holds `Busy`, so no other request links a name between this read and the symlink.
        match task::name_of(Path::new(&self.root), &self.task) {
            Ok(None) => {}
            Ok(Some(_)) => return refused("already named"),
            Err(e) => {
                self.note("error", &format!("{}: {e}", self.root));
                return refused("could not read the task root");
            }
        }

        // One symlink(2), so a name another task or directory holds fails with EEXIST.
        match symlink(&self.task, Path::new(&self.root).join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return refused("name taken"),
            Err(e) => {
                self.note("error", &format!("name {}: {e}", json_string(name)));
                return refused("could not create the name");
            }
        }

        self.note("named", &format!("name={}", json_string(name)));

        Reply::started(name)
    }
}

struct Busy;

impl Busy {
    fn take() -> Option<Self> {
        (!BUSY.swap(true, Ordering::SeqCst)).then_some(Self)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

impl Server for Launcher {
    fn handle(&'static self, conn: UnixStream) {
        if let Some(reply) = self.answer(&conn) {
            let _ = (&conn).write_all(reply.as_bytes());
        }
        let _ = conn.shutdown(Shutdown::Write);
    }

    fn overloaded(&self, conn: UnixStream) {
        self.note("refused", "reason=\"connections\"");
        let reply = Reply::unattributed("too many connections").line();
        let _ = (&conn).write_all(reply.as_bytes());
    }

    fn spawn_failed(&self, e: &io::Error) {
        self.note("error", &format!("thread: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        serve: Serve,
    }

    #[test]
    fn serve_draws_every_two_seconds_by_default() {
        let cli = Cli::parse_from(
            "claude-task --zenity z --prompt-timeout 1 --tmux t --child-tmux-conf c \
             --systemctl s --claude c --claude-task c --projects-dir p --task-root r \
             --runtime-dir r --start-timeout 1 --parent 1 demo"
                .split_whitespace(),
        );

        assert_eq!(cli.serve.draw_interval.get(), 2);
    }
}
