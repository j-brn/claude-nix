//! The session's tmux pane and server, the client that shows them and the locks prompts take.

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::{env, fs, io, str};

use host_service::{task, wait, without_ld};
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use nix::unistd::geteuid;

use super::wire::{CONTEXT_LIMIT, digits};
use crate::limits::OUTPUT_LIMIT;
use crate::locks::{pane_lock, pane_wait_lock, prompt_dir, session_wait_lock};

pub(super) const TMUX_TIMEOUT: Duration = Duration::from_secs(5);
const CAPTURE_LIMIT: usize = 1024 * 1024;
const DISPLAY_LIMIT: u64 = 4096;
// The variables that make the dynamic linker load other code.
const LOADER_ENV: [&str; 3] = ["LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT"];
// A control mode client has no terminal to show a prompt on.
pub(super) const CLIENT_FILTER: &str = "#{!:#{client_control_mode}}";
pub(super) const CLIENT_FORMAT: &str =
    "#{client_activity} #{client_created} #{client_pid} #{session_id} #{client_name}";

/// A failed look at the meta session, which may still be there.
#[derive(Debug)]
pub(super) struct Unclear;

pub(crate) struct Terminal {
    pub(super) tmux: PathBuf,
    pub(super) socket: Option<PathBuf>,
    pub(super) server: String,
    pub(super) pane: String,
    pub(super) dir: PathBuf,
    pub(super) display: Option<PathBuf>,
    pub(crate) origin: Option<String>,
    pub(super) last_shown: Mutex<Option<Instant>>,
}

impl Terminal {
    pub(crate) fn from_env(tmux: PathBuf) -> Option<Self> {
        Self::from_vars(tmux, |name| env::var_os(name))
    }

    fn from_vars(tmux: PathBuf, var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let var = |name: &str| var(name).filter(|value| !value.is_empty());
        let runtime = PathBuf::from(var("XDG_RUNTIME_DIR")?);
        let pane = var("TMUX_PANE")?.into_string().ok()?;
        let tmux_var = var("TMUX")?;
        let (_, server) = split_tmux(tmux_var.to_str()?)?;
        let origin = var("CLAUDE_PROMPT_ORIGIN")
            .and_then(|origin| origin.into_string().ok())
            .filter(|origin| task::is_session(origin.as_bytes()));
        // A prompt on another session's terminal must say which session asks.
        let display = var("CLAUDE_PROMPT_DISPLAY")
            .map(PathBuf::from)
            .filter(|display| display.is_absolute() && origin.is_some());

        if var("CLAUDE_JAIL_TMUX")? != "1"
            || !runtime.is_absolute()
            || !is_id(&pane, '%')
            || !digits(server)
        {
            return None;
        }

        Some(Self {
            tmux,
            socket: None,
            server: server.to_string(),
            pane,
            dir: prompt_dir(&runtime),
            display,
            origin,
            last_shown: Mutex::default(),
        })
    }

    pub(super) fn command(&self) -> Command {
        let mut command = Command::new(&self.tmux);

        // The working directory of a host helper is the repository, which a jail can write to.
        without_ld(&mut command).current_dir("/");

        if let Some(socket) = &self.socket {
            command.arg("-S").arg(socket);
        }

        command
    }

    /// The start of a command that prints the id of a new session, which runs what the caller adds.
    pub(super) fn new_session(&self) -> Command {
        let mut command = self.command();

        command.args(["-N", "new-session", "-d", "-P", "-F", "#{session_id}"]);

        let names = env::vars_os().map(|(name, _)| name).filter(|name| {
            name.as_bytes().starts_with(b"LD_") && !LOADER_ENV.iter().any(|known| name == known)
        });

        // Empty, since the server adds its own value to an absent one. The first ones always, since
        // another launch may have started the server, with names this process does not have.
        for mut name in LOADER_ENV.map(OsString::from).into_iter().chain(names) {
            name.push("=");
            command.arg("-e").arg(name);
        }

        command.arg("--");

        command
    }

    pub(super) fn is(&self, other: &Self) -> bool {
        (&self.server, &self.pane) == (&other.server, &other.pane)
    }

    // `None` without a meta session: no display file, or the server or pane it names is gone.
    pub(super) fn displayed(&self) -> Result<Option<Self>, Unclear> {
        let Some(display) = &self.display else {
            return Ok(None);
        };
        let file = match host_service::open_regular(display) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            file => file.map_err(|_| Unclear)?,
        };
        let target = self.read_display(file).ok_or(Unclear)?;
        let (status, out) = wait(
            target
                .command()
                .args(["display-message", "-p", "-t"])
                .arg(&target.pane)
                .arg("#{pid} #{pane_id}"),
            Instant::now() + TMUX_TIMEOUT,
            OUTPUT_LIMIT,
        )
        .ok_or(Unclear)?;

        if !status.success() {
            return if target.socket.as_deref().is_some_and(refuses) {
                Ok(None)
            } else {
                Err(Unclear)
            };
        }

        // Another server may have taken over the socket path since the file was written, and tmux
        // prints no id for a pane that is gone.
        let (server, pane) = str::from_utf8(&out)
            .ok()
            .and_then(|out| out.strip_suffix('\n')?.split_once(' '))
            .filter(|(server, pane)| digits(server) && (pane.is_empty() || is_id(pane, '%')))
            .ok_or(Unclear)?;

        Ok((server == target.server && pane == target.pane).then_some(target))
    }

    fn read_display(&self, mut file: File) -> Option<Self> {
        let meta = file.metadata().ok()?;
        let mut text = String::new();

        if meta.uid() != geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || (&mut file)
                .take(DISPLAY_LIMIT)
                .read_to_string(&mut text)
                .ok()? as u64
                == DISPLAY_LIMIT
        {
            return None;
        }

        let (tmux, pane) = text.strip_suffix('\n')?.split_once('\n')?;
        let (socket, server) = split_tmux(tmux)?;

        if !socket.starts_with('/') || !digits(server) || !is_id(pane, '%') {
            return None;
        }

        Some(Self {
            tmux: self.tmux.clone(),
            socket: Some(socket.into()),
            server: server.to_string(),
            pane: pane.to_string(),
            dir: self.dir.clone(),
            display: None,
            origin: None,
            last_shown: Mutex::default(),
        })
    }

    // Those on the pane's session, so not one that a prompt has switched away from it.
    pub(super) fn pane_clients(&self) -> Option<Vec<Client>> {
        self.clients(&["-t", &self.pane])
    }

    pub(super) fn server_clients(&self) -> Option<Vec<Client>> {
        self.clients(&[])
    }

    fn clients(&self, target: &[&str]) -> Option<Vec<Client>> {
        let (status, out) = wait(
            self.command().arg("list-clients").args(target).args([
                "-f",
                CLIENT_FILTER,
                "-F",
                CLIENT_FORMAT,
            ]),
            Instant::now() + TMUX_TIMEOUT,
            OUTPUT_LIMIT,
        )?;

        if !status.success() {
            return None;
        }

        str::from_utf8(&out)
            .ok()?
            .lines()
            .map(Client::parse)
            .collect()
    }

    pub(super) fn context(&self) -> String {
        let capture = wait(
            self.command()
                .args(["capture-pane", "-p", "-t"])
                .arg(&self.pane)
                .args(["-S", "-500"]),
            Instant::now() + TMUX_TIMEOUT,
            CAPTURE_LIMIT,
        )
        // A capture that fills the limit was cut off, so its end is not the screen's.
        .filter(|(status, out)| status.success() && out.len() < CAPTURE_LIMIT)
        .map(|(_, out)| out)
        .unwrap_or_default();

        capture_text(&capture)
    }

    pub(super) fn private_dir(&self) -> Option<()> {
        host_service::private_dir(&self.dir).then_some(())
    }

    pub(super) fn lock(&self) -> Lock {
        self.lock_as(FlockArg::LockExclusiveNonblock)
    }

    // Shared, so that two prompts that probe at once do not take each other for a third one.
    pub(super) fn is_busy(&self) -> bool {
        matches!(self.lock_as(FlockArg::LockSharedNonblock), Lock::Busy)
    }

    fn lock_as(&self, arg: FlockArg) -> Lock {
        Lock::take(&pane_lock(&self.dir, &self.server, &self.pane), arg)
    }

    // The launcher and claude-attach probe it with a shared lock to show that this session waits
    // on a prompt.
    pub(super) fn wait_lock(&self) -> Lock {
        let run = self.display.as_deref().and_then(Path::parent);
        let path = match (&self.origin, run) {
            (Some(origin), Some(run)) => session_wait_lock(run, origin),
            _ => pane_wait_lock(&self.dir, &self.server, &self.pane),
        };

        Lock::take(&path, FlockArg::LockExclusiveNonblock)
    }
}

pub(super) enum Lock {
    Held(Flock<File>),
    Busy,
    Unavailable,
}

impl Lock {
    fn take(path: &Path, arg: FlockArg) -> Self {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path);
        let Ok(file) = file else {
            return Self::Unavailable;
        };

        match Flock::lock(file, arg) {
            Ok(lock) => Self::Held(lock),
            Err((_, Errno::EWOULDBLOCK)) => Self::Busy,
            Err(_) => Self::Unavailable,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Client {
    pub(super) activity: u64,
    pub(super) created: u64,
    pub(super) pid: u32,
    pub(super) session: String,
    pub(super) name: String,
}

impl Client {
    fn parse(line: &str) -> Option<Self> {
        let [activity, created, pid, session, name] = line.splitn(5, ' ').collect::<Vec<_>>()[..]
        else {
            return None;
        };

        if !digits(activity)
            || !digits(created)
            || !digits(pid)
            || !is_id(session, '$')
            || !name.starts_with('/')
            || name.chars().any(char::is_control)
        {
            return None;
        }

        Some(Self {
            activity: activity.parse().ok()?,
            created: created.parse().ok()?,
            pid: pid.parse().ok()?,
            session: session.to_string(),
            name: name.to_string(),
        })
    }

    // The system gives the name of a closed terminal to the next one, so a name alone names no client.
    pub(super) fn is(&self, other: &Self) -> bool {
        (&self.name, self.created, self.pid) == (&other.name, other.created, other.pid)
    }
}

// Whether no server listens on `socket` any more.
fn refuses(socket: &Path) -> bool {
    UnixStream::connect(socket).is_err_and(|e| {
        matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        )
    })
}

fn capture_text(capture: &[u8]) -> String {
    let text = String::from_utf8_lossy(capture)
        .replace('\0', "")
        .replace('\t', " ");
    let text = text.trim_end();
    let start = match text.len().checked_sub(CONTEXT_LIMIT) {
        None | Some(0) => 0,
        Some(cut) => text.as_bytes()[cut - 1..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(text.len(), |i| cut + i),
    };

    text[start..].to_string()
}

// TMUX is `socket,pid,session`, and the socket path may itself contain commas.
fn split_tmux(tmux: &str) -> Option<(&str, &str)> {
    match tmux.rsplitn(3, ',').collect::<Vec<_>>()[..] {
        [_, pid, socket] => Some((socket, pid)),
        _ => None,
    }
}

pub(super) fn is_id(id: &str, sigil: char) -> bool {
    id.strip_prefix(sigil).is_some_and(digits)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    use std::os::unix::net::UnixListener;
    use std::thread;

    use nix::sys::stat::Mode;
    use nix::unistd::mkfifo;
    use test_support::{Tmux, WAIT, Zenity, bash, wait_until};

    use super::*;
    use crate::answer::Answer;
    use crate::prompt::Prompt;
    use crate::terminal::fixture::{KILL, SCREEN, setup};

    const META: &str = "/run/meta.sock";

    fn write_display_file(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn routed(name: &str, timeout: u32) -> (Prompt, Tmux, Zenity, PathBuf, PathBuf) {
        let (mut prompt, tmux, z, socket) = setup(name, timeout);
        let display = socket.parent().unwrap().with_file_name("display");
        let terminal = prompt.terminal.as_mut().unwrap();

        terminal.display = Some(display.clone());
        terminal.origin = Some("app".into());
        write_display_file(&display, &format!("{META},88,0\n%5\n"));
        tmux.set("list-clients", "", 0);
        tmux.set("socket.list-clients", "1 1 5 $0 /dev/pts/5\n", 0);
        tmux.set("socket.display-message", "88 %5\n", 0);

        (prompt, tmux, z, socket, display)
    }

    #[test]
    fn terminal_needs_a_valid_tmux_environment() {
        let terminal = |vars: &[(&str, &str)]| {
            let vars: Vec<(String, OsString)> = vars
                .iter()
                .map(|(name, value)| (name.to_string(), value.into()))
                .collect();

            Terminal::from_vars(PathBuf::from("/bin/tmux"), |name| {
                vars.iter()
                    .find(|(var, _)| var == name)
                    .map(|(_, value)| value.clone())
            })
        };
        let good = [
            ("CLAUDE_JAIL_TMUX", "1"),
            ("TMUX", "/run/a,b/sock,4242,0"),
            ("TMUX_PANE", "%7"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ];
        let found = terminal(&good).unwrap();

        assert_eq!((found.server.as_str(), found.pane.as_str()), ("4242", "%7"));
        assert_eq!(found.dir, Path::new("/run/user/1000/claude-prompt"));
        assert_eq!((found.display, found.origin), (None, None));

        for (display, origin, routed) in [
            ("/run/d", "app", (Some("/run/d"), Some("app"))),
            ("run/d", "app", (None, Some("app"))),
            ("/run/d", "app+api", (Some("/run/d"), Some("app+api"))),
            ("/run/d", "a.b", (None, None)),
            ("/run/d", "app+", (None, None)),
            ("/run/d", "+api", (None, None)),
            ("/run/d", "app+API", (None, None)),
            ("/run/d", "#{pid}", (None, None)),
            ("/run/d", "", (None, None)),
        ] {
            let vars = [
                &good[..],
                &[
                    ("CLAUDE_PROMPT_DISPLAY", display),
                    ("CLAUDE_PROMPT_ORIGIN", origin),
                ],
            ]
            .concat();
            let found = terminal(&vars).unwrap();

            assert_eq!(
                (found.display.as_deref(), found.origin.as_deref()),
                (routed.0.map(Path::new), routed.1),
                "{display} {origin}"
            );
        }

        for (name, value) in [
            ("CLAUDE_JAIL_TMUX", "yes"),
            ("TMUX", "/run/sock,42x,0"),
            ("TMUX", "4242,0"),
            ("TMUX", ""),
            ("TMUX_PANE", "7"),
            ("TMUX_PANE", "%"),
            ("XDG_RUNTIME_DIR", "run/user/1000"),
        ] {
            let mut vars = good.to_vec();

            vars.retain(|(var, _)| *var != name);
            vars.push((name, value));
            assert!(terminal(&vars).is_none(), "{name}={value}");
        }

        for missing in good.map(|(name, _)| name) {
            let vars: Vec<_> = good
                .iter()
                .copied()
                .filter(|(name, _)| *name != missing)
                .collect();

            assert!(terminal(&vars).is_none(), "{missing}");
        }
    }

    #[test]
    fn display_file_must_be_a_private_regular_file_naming_a_pane() {
        let (prompt, _tmux, _z, _, display) = routed("display-file", 5);
        let terminal = prompt.terminal.as_ref().unwrap();
        let good = format!("{META},88,0\n%5\n");
        let target = terminal.displayed().unwrap().unwrap();

        assert_eq!(
            (
                target.socket.as_deref(),
                target.server.as_str(),
                target.pane.as_str()
            ),
            (Some(Path::new(META)), "88", "%5")
        );

        write_display_file(&display, "/run/a,b.sock,88,0\n%5\n");
        assert_eq!(
            terminal.displayed().unwrap().unwrap().socket.as_deref(),
            Some(Path::new("/run/a,b.sock"))
        );

        for text in [
            format!("{META},88,0\n%x\n"),
            format!("{META},88,0\n5\n"),
            format!("{META},88,0\n%\n"),
            format!("{META},88,0\n%5"),
            format!("{META},88,0\n%5\n\n"),
            format!("{META},8x,0\n%5\n"),
            "run/meta.sock,88,0\n%5\n".into(),
            "88,0\n%5\n".into(),
            format!("/run/{},88,0\n%5\n", "a".repeat(4096)),
        ] {
            write_display_file(&display, &text);
            assert!(terminal.displayed().is_err(), "{text:?}");
        }

        write_display_file(&display, &good);
        fs::set_permissions(&display, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(terminal.displayed().is_err());

        let real = display.with_file_name("real");

        write_display_file(&real, &good);
        fs::remove_file(&display).unwrap();
        symlink(&real, &display).unwrap();
        assert!(terminal.displayed().is_err());

        fs::remove_file(&display).unwrap();
        mkfifo(&display, Mode::from_bits_truncate(0o600)).unwrap();
        assert!(terminal.displayed().is_err());

        fs::remove_file(&display).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&display).unwrap();
        assert!(terminal.displayed().is_err());
    }

    #[test]
    fn a_meta_session_that_is_gone_differs_from_a_failed_look() {
        let (prompt, tmux, _z, socket, display) = routed("display-server", 5);
        let terminal = prompt.terminal.as_ref().unwrap();
        let meta = socket.parent().unwrap().with_file_name("meta.sock");
        let out = tmux.path().with_file_name("socket.display-message.out");

        write_display_file(&display, &format!("{},88,0\n%5\n", meta.display()));

        for (output, gone) in [
            ("89 %5\n", true),
            ("88 \n", true),
            ("88 %5", false),
            ("88\n", false),
            ("", false),
        ] {
            tmux.set("socket.display-message", output, 0);

            match terminal.displayed() {
                Ok(None) => assert!(gone, "{output:?}"),
                Err(Unclear) => assert!(!gone, "{output:?}"),
                Ok(Some(_)) => panic!("{output:?}"),
            }
        }

        tmux.set("socket.display-message", "", 1);
        assert!(terminal.displayed().is_ok_and(|meta| meta.is_none()));

        let listener = UnixListener::bind(&meta).unwrap();

        assert!(terminal.displayed().is_err());
        drop(listener);
        assert!(terminal.displayed().is_ok_and(|meta| meta.is_none()));

        // The read of a pipe nobody writes to outlasts the limit.
        fs::remove_file(&out).unwrap();
        mkfifo(&out, Mode::from_bits_truncate(0o600)).unwrap();
        assert!(terminal.displayed().is_err());
        // Ends the reader the killed script left behind.
        drop(
            fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&out)
                .unwrap(),
        );

        fs::remove_file(&display).unwrap();
        assert!(terminal.displayed().is_ok_and(|meta| meta.is_none()));
    }

    #[test]
    fn tmux_starts_in_the_root_without_a_library_path() {
        let (mut prompt, _tmux, _z, _) = setup("clean-tmux", 5);
        let terminal = prompt.terminal.as_mut().unwrap();

        terminal.tmux = bash();

        let output = terminal
            .command()
            .args(["-c", "echo \"$PWD ${LD_LIBRARY_PATH-unset}\""])
            .output()
            .unwrap();

        assert_eq!(str::from_utf8(&output.stdout), Ok("/ unset\n"));
    }

    #[test]
    fn a_program_in_a_new_session_does_not_get_the_servers_libraries() {
        let (mut prompt, _tmux, z, socket) = setup("library-path", 5);
        let shown = z.path().with_file_name("shown");
        let socket = socket.parent().unwrap().with_file_name("real.sock");
        let terminal = prompt.terminal.as_mut().unwrap();

        terminal.tmux = "tmux".into();
        terminal.socket = Some(socket.clone());

        let started = Command::new("tmux")
            .arg("-S")
            .arg(&socket)
            .args([
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "--",
                "sleep",
                "1000",
            ])
            .env_remove("TMUX")
            .env("LD_LIBRARY_PATH", "/none")
            // Not in this process, and ignored with a message, since there is no such file.
            .env("LD_PRELOAD", "/none")
            .status()
            .unwrap();
        let shows = |command: &mut Command, text: &str| {
            let _ = fs::remove_file(&shown);
            let ran = command
                .arg(bash())
                .args([
                    "-c",
                    "echo \"[${LD_LIBRARY_PATH-unset} ${LD_PRELOAD-unset}]\" > \"$0\"",
                ])
                .arg(&shown)
                .output()
                .unwrap();

            ran.status.success()
                && wait_until(
                    || fs::read_to_string(&shown).is_ok_and(|now| now == text),
                    WAIT,
                )
        };
        let servers = shows(
            terminal.command().args(["new-session", "-d", "--"]),
            "[/none /none]\n",
        );
        let emptied = shows(&mut terminal.new_session(), "[ ]\n");

        terminal.command().arg("kill-server").status().unwrap();
        assert!(started.success() && env::var_os("LD_PRELOAD").is_none());
        assert!(servers && emptied, "{servers} {emptied}");
    }

    #[test]
    fn terminal_moves_the_most_recently_active_client() {
        let (prompt, tmux, _, _) = setup("latest", 5);

        tmux.set(
            "list-clients",
            "5 1 1 $0 /dev/pts/1\n9 1 2 $0 /dev/pts/2\n7 1 3 $0 /dev/pts/3\n",
            0,
        );

        let answer = thread::scope(|s| {
            s.spawn(|| tmux.answer("allow"));

            prompt.ask(&[], "run?", &|| true)
        });
        let calls = tmux.calls();

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(calls[3], ["switch-client", "-c", "/dev/pts/2", "-t", "$1"]);
        assert_eq!(calls[6], ["switch-client", "-c", "/dev/pts/2", "-t", "$0"]);
    }

    #[test]
    fn terminal_shows_zenity_for_a_malformed_client_list() {
        let (prompt, tmux, z, _) = setup("bad-client", 5);
        let lists = [
            "1 1 9 $0 dev/pts/9\n",
            "1 1 9 $0 /dev/pts/\x1b9\n",
            "1 1 9 $0 /dev/\u{9b}9\n",
            "x 1 9 $0 /dev/pts/9\n",
            "1 x 9 $0 /dev/pts/9\n",
            "1 1 x $0 /dev/pts/9\n",
            "1 1 9 0 /dev/pts/9\n",
            "1 1 9 $0\n",
            "2 1 9 $0 /dev/pts/9\n1 1 8 $0 pts/8\n",
        ];

        for list in lists {
            tmux.set("list-clients", list, 0);
            assert_eq!(
                prompt.ask(&[], "run?", &|| true),
                Answer::Allowed,
                "{list:?}"
            );
        }

        assert_eq!(z.prompts().len(), lists.len());
        assert!(
            tmux.calls()
                .iter()
                .all(|call| call.first().is_some_and(|arg| arg == "list-clients"))
        );
    }

    #[test]
    fn a_whole_question_that_tmux_fails_to_show_gets_no_dialog_that_cuts_it_off() {
        let (prompt, tmux, z, _) = setup("whole-failed", 5);
        let ask = |rows| {
            let text = vec!["row"; rows].join("\n");

            prompt.ask_whole(Instant::now() + Duration::from_secs(5), &[], &text, &|| {
                true
            })
        };

        tmux.set("new-session", "", 1);
        assert_eq!(ask(36), Answer::NoTerminal);
        assert!(z.args().is_empty());
        assert!(!prompt.is_open());
        assert_eq!(ask(35), Answer::Allowed);
        assert_eq!(z.prompts().len(), 1);
    }

    #[test]
    fn a_terminal_shows_a_whole_question_of_any_length() {
        let (prompt, tmux, z, _) = setup("whole", 5);
        let text = vec!["row"; 100].join("\n");
        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| tmux.answer("allow"));
            let deadline = Instant::now() + Duration::from_secs(5);

            (
                prompt.ask_whole(deadline, &[], &text, &|| true),
                program.join().unwrap(),
            )
        });

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(question[4], text);
        assert!(z.args().is_empty());
    }

    fn captured(name: &str, output: &str, status: i32) -> String {
        let (prompt, tmux, z, _) = setup(name, 5);

        tmux.set("capture-pane", output, status);

        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| tmux.answer("allow"));

            (prompt.ask(&[], "run?", &|| true), program.join().unwrap())
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(z.args().is_empty());

        question[5].clone()
    }

    #[test]
    fn terminal_shows_the_prompt_whatever_the_capture() {
        assert_eq!(captured("no-capture", "partial", 1), "");
        assert_eq!(captured("nul-capture", "a\0b\tc\n\n\n", 0), "ab c");
        assert_eq!(
            captured("full-capture", &"x\n".repeat(CAPTURE_LIMIT / 2), 0),
            ""
        );
        assert_eq!(
            captured("under-capture", &"x\n".repeat(CAPTURE_LIMIT / 2 - 1), 0).len(),
            CONTEXT_LIMIT - 1
        );

        let long: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let context = captured("long-capture", &long, 0);

        assert!(context.len() <= CONTEXT_LIMIT);
        assert!(context.ends_with("\nline 19999"));
        assert!(long.contains(&format!("\n{context}\n")));
    }

    #[test]
    fn context_keeps_the_end_of_the_capture_in_whole_lines() {
        let line = "x".repeat(99) + "\n";
        let exact = "y".repeat(CONTEXT_LIMIT);

        assert_eq!(capture_text(b"a\0b\tc\r\n\xff\n  \n\n"), "ab c\r\n\u{fffd}");
        assert_eq!(capture_text(b""), "");
        assert_eq!(
            capture_text(line.repeat(1000).as_bytes()),
            line.repeat(655).trim_end()
        );
        assert_eq!(capture_text(exact.as_bytes()), exact);
        assert_eq!(capture_text(format!("a\n{exact}").as_bytes()), exact);
        assert_eq!(capture_text(format!("{exact}y").as_bytes()), "");
    }

    fn call(args: &[&str]) -> Vec<String> {
        args.iter().map(ToString::to_string).collect()
    }

    fn on(socket: &str, args: &[&str]) -> Vec<String> {
        call(&[&["-S", socket], args].concat())
    }

    fn look_calls() -> [Vec<String>; 3] {
        [
            call(&[
                "list-clients",
                "-t",
                "%3",
                "-f",
                CLIENT_FILTER,
                "-F",
                CLIENT_FORMAT,
            ]),
            on(
                META,
                &["display-message", "-p", "-t", "%5", "#{pid} #{pane_id}"],
            ),
            on(
                META,
                &[
                    "list-clients",
                    "-t",
                    "%5",
                    "-f",
                    CLIENT_FILTER,
                    "-F",
                    CLIENT_FORMAT,
                ],
            ),
        ]
    }

    #[test]
    fn terminal_shows_on_the_displayed_pane_and_queues_on_its_lock() {
        let (prompt, tmux, z, socket, _) = routed("routed", 10);
        let meta_lock = socket.with_file_name("88.5.lock");

        let held = hold(&meta_lock);
        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| {
                assert!(looked(&tmux));
                drop(held);
                tmux.answer("allow")
            });

            (
                prompt.ask(&["--title=T"], "run?", &|| true),
                program.join().unwrap(),
            )
        });
        let exe = env::current_exe().unwrap();

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(
            question,
            ["ask", question[1].as_str(), "app: T", "", "run?", SCREEN]
        );
        let calls = tmux.calls();
        let look = look_calls();
        let showing = calls.iter().position(|call| call[0] == "capture-pane");
        let (looks, showing) = calls.split_at(showing.unwrap());

        assert!(looks.len() >= 6, "{looks:?}");
        assert!(looks.chunks(3).all(|calls| calls == look), "{looks:?}");
        assert_eq!(
            showing,
            [
                call(&["capture-pane", "-p", "-t", "%3", "-S", "-500"]),
                on(
                    META,
                    &[
                        "-N",
                        "new-session",
                        "-d",
                        "-P",
                        "-F",
                        "#{session_id}",
                        "-e",
                        "LD_LIBRARY_PATH=",
                        "-e",
                        "LD_PRELOAD=",
                        "-e",
                        "LD_AUDIT=",
                        "--",
                        exe.to_str().unwrap(),
                        "prompt",
                        socket.to_str().unwrap(),
                    ]
                ),
                on(META, &["switch-client", "-c", "/dev/pts/5", "-t", "$1"]),
                look[0].clone(),
                look[1].clone(),
                look[2].clone(),
                on(
                    META,
                    &["list-clients", "-f", CLIENT_FILTER, "-F", CLIENT_FORMAT]
                ),
                on(META, &["switch-client", "-c", "/dev/pts/5", "-t", "$0"]),
                on(META, &KILL),
            ]
        );
        assert!(z.args().is_empty());
        assert!(!socket.with_file_name("77.3.lock").exists());
    }

    #[test]
    fn a_line_session_holds_its_own_wait_lock_and_names_itself_in_the_title() {
        let (mut prompt, tmux, _, socket, display) = routed("line-origin", 10);
        let meta_lock = socket.with_file_name("88.5.lock");
        let wait_lock = display.with_file_name("app+api.prompt.lock");

        prompt.terminal.as_mut().unwrap().origin = Some("app+api".into());
        let held = hold(&meta_lock);
        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| {
                assert!(looked(&tmux));
                assert!(!wait_lock_free(&wait_lock));
                drop(held);
                tmux.answer("allow")
            });

            (
                prompt.ask(&["--title=T"], "run?", &|| true),
                program.join().unwrap(),
            )
        });

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(question[2], "app+api: T");
        assert!(wait_lock_free(&wait_lock));
        assert!(!display.with_file_name("app.prompt.lock").exists());
    }

    // The lock is held before the prompt starts. The second look comes after the first one found it so.
    fn looked(tmux: &Tmux) -> bool {
        wait_until(
            || {
                let calls = tmux.calls();

                calls
                    .iter()
                    .filter(|call| call[0] == "list-clients")
                    .count()
                    >= 2
            },
            10,
        )
    }

    fn wait_lock_free(path: &Path) -> bool {
        Flock::lock(File::open(path).unwrap(), FlockArg::LockSharedNonblock).is_ok()
    }

    #[test]
    fn terminal_holds_the_wait_lock_from_the_queue_to_the_answer() {
        let (prompt, tmux, z, socket, display) = routed("wait-lock", 10);
        let meta_lock = socket.with_file_name("88.5.lock");
        let wait_lock = display.with_file_name("app.prompt.lock");

        let held = hold(&meta_lock);
        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(looked(&tmux));
                assert!(!wait_lock_free(&wait_lock));
                drop(held);
                tmux.answer("allow");
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(wait_lock_free(&wait_lock));
        assert_eq!(
            fs::symlink_metadata(&wait_lock).unwrap().mode() & 0o7777,
            0o600
        );
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_probe_on_the_wait_lock_delays_the_prompt_but_never_refuses_it() {
        let (prompt, tmux, z, _, display) = routed("wait-probe", 10);
        let wait_lock = display.with_file_name("app.prompt.lock");
        let probe = Flock::lock(
            File::create(&wait_lock).unwrap(),
            FlockArg::LockSharedNonblock,
        )
        .unwrap();
        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(looked(&tmux));
                drop(probe);
                tmux.answer("allow");
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_refuses_a_prompt_whose_requester_left_while_it_waited_on_the_wait_lock() {
        let (prompt, tmux, z, _, display) = routed("wait-left", 10);
        let wait_lock = display.with_file_name("app.prompt.lock");
        let _held = Flock::lock(
            File::create(&wait_lock).unwrap(),
            FlockArg::LockExclusiveNonblock,
        )
        .unwrap();

        assert_eq!(prompt.ask(&[], "run?", &|| false), Answer::Refused);
        assert!(
            !tmux
                .calls()
                .iter()
                .any(|call| call.contains(&"new-session".to_string()))
        );
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_shows_on_the_displayed_pane_without_its_wait_lock_file() {
        let (prompt, tmux, z, _, display) = routed("wait-unopened", 5);

        fs::create_dir(display.with_file_name("app.prompt.lock")).unwrap();
        thread::scope(|s| {
            s.spawn(|| tmux.answer("allow"));

            assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        });

        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_takes_no_wait_lock_for_its_own_pane() {
        let (prompt, tmux, _z, _, display) = routed("wait-own", 5);

        tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);
        thread::scope(|s| {
            s.spawn(|| tmux.answer("allow"));

            assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        });

        assert!(!display.with_file_name("app.prompt.lock").exists());
    }

    #[test]
    fn terminal_shows_nothing_on_another_server_after_the_wait() {
        let (prompt, tmux, z, socket, _) = routed("routed-changed", 8);
        let meta_lock = socket.with_file_name("88.5.lock");

        let held = hold(&meta_lock);
        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(looked(&tmux));
                tmux.set("socket.display-message", "89 %5\n", 0);
                drop(held);
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::NoTerminal);
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_prefers_a_client_on_its_own_pane() {
        let (prompt, tmux, z, _, _) = routed("own-client", 5);

        tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| tmux.answer("allow"));

            (prompt.ask(&[], "run?", &|| true), program.join().unwrap())
        });

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(question[2], "app");
        assert!(
            tmux.calls()
                .iter()
                .all(|call| call[0] != "-S" || call[2] != "switch-client")
        );
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_child_without_a_meta_session_waits_for_its_own_client() {
        let (prompt, tmux, z, socket, display) = routed("no-meta", 20);
        let wait_lock = display.with_file_name("app.prompt.lock");

        // First another server listens on the socket the file names, then the file is gone.
        tmux.set("socket.display-message", "89 %5\n", 0);

        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| {
                assert!(looked(&tmux));
                fs::remove_file(&display).unwrap();
                assert!(!wait_lock_free(&wait_lock));
                assert!(wait_until(
                    || fs::read_dir(socket.parent().unwrap())
                        .unwrap()
                        .all(|entry| wait_lock_free(&entry.unwrap().path())),
                    10
                ));
                tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

                let (mut stream, question) = tmux.question();

                assert!(!wait_lock_free(&wait_lock));
                stream.write_all(b"allow\n").unwrap();

                question
            });

            (
                prompt.ask(&["--title=T"], "run?", &|| true),
                program.join().unwrap(),
            )
        });

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(question[2], "app: T");
        assert!(wait_lock_free(&wait_lock));
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_child_waits_for_a_client_of_the_meta_session() {
        let (prompt, tmux, z, _, display) = routed("meta-attach", 20);
        let wait_lock = display.with_file_name("app.prompt.lock");

        tmux.set("socket.list-clients", "", 0);

        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(looked(&tmux));
                assert!(!wait_lock_free(&wait_lock));
                assert_eq!(tmux.showings(), 0);
                tmux.set("socket.list-clients", "1 1 5 $0 /dev/pts/5\n", 0);
                tmux.answer("allow");
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_childs_prompt_moves_from_the_meta_session_to_its_own_client() {
        let (prompt, tmux, z, socket, _) = routed("meta-to-own", 20);
        let meta_lock = socket.with_file_name("88.5.lock");
        let own_lock = socket.with_file_name("77.3.lock");
        let answer = thread::scope(|s| {
            s.spawn(|| {
                let (mut stream, _) = tmux.question();

                assert!(!wait_lock_free(&meta_lock));
                tmux.set("list-clients", "1 9999999999 9 $0 /dev/pts/9\n", 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                drop(stream);
                assert!(wait_until(|| tmux.showings() == 2, 10));

                let (mut stream, _) = tmux.question();

                assert!(!wait_lock_free(&meta_lock));
                assert!(!wait_lock_free(&own_lock));
                stream.write_all(b"allow\n").unwrap();
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(wait_lock_free(&own_lock));
        assert!(z.args().is_empty());
    }

    fn hold(path: &Path) -> Flock<File> {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(path.parent().unwrap())
            .unwrap();

        Flock::lock(File::create(path).unwrap(), FlockArg::LockExclusiveNonblock).unwrap()
    }

    #[test]
    fn a_childs_prompt_on_its_own_client_takes_the_meta_panes_lock_too() {
        let (prompt, tmux, z, socket, display) = routed("both-locks", 20);
        let wait_lock = display.with_file_name("app.prompt.lock");
        let meta_lock = socket.with_file_name("88.5.lock");
        let own_lock = socket.with_file_name("77.3.lock");
        let held = hold(&meta_lock);

        tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(looked(&tmux));
                thread::sleep(Duration::from_millis(1500));
                assert_eq!(tmux.showings(), 0);
                // Kept while the other is busy, it would hold up a prompt that needs only this one.
                assert!(wait_until(|| wait_lock_free(&own_lock), 10));
                assert!(!wait_lock_free(&wait_lock));
                drop(held);

                let (mut stream, _) = tmux.question();

                assert!(!wait_lock_free(&meta_lock));
                assert!(!wait_lock_free(&own_lock));
                stream.write_all(b"allow\n").unwrap();
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(wait_lock_free(&meta_lock));
        assert!(wait_lock_free(&own_lock));
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_childs_prompt_waits_while_it_is_unclear_whether_there_is_a_meta_session() {
        for (name, command) in [
            ("unclear-server", "socket.display-message"),
            ("unclear-clients", "socket.list-clients"),
        ] {
            let (prompt, tmux, z, socket, display) = routed(name, 20);
            let meta_lock = socket.with_file_name("88.5.lock");
            let wait_lock = display.with_file_name("app.prompt.lock");
            let meta = socket.parent().unwrap().with_file_name("meta.sock");
            let _listener = UnixListener::bind(&meta).unwrap();

            write_display_file(&display, &format!("{},88,0\n%5\n", meta.display()));
            tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);
            tmux.set(command, "", 1);

            let answer = thread::scope(|s| {
                s.spawn(|| {
                    assert!(looked(&tmux));
                    thread::sleep(Duration::from_millis(1500));
                    assert_eq!(tmux.showings(), 0);
                    assert!(!wait_lock_free(&wait_lock));
                    tmux.set("socket.display-message", "88 %5\n", 0);
                    tmux.set("socket.list-clients", "", 0);

                    let (mut stream, _) = tmux.question();

                    assert!(!wait_lock_free(&meta_lock));
                    stream.write_all(b"allow\n").unwrap();
                });

                prompt.ask(&[], "run?", &|| true)
            });

            assert_eq!(answer, Answer::Allowed, "{name}");
            assert!(z.args().is_empty());
        }
    }

    #[test]
    fn a_prompt_that_stays_unclear_ends_unshown_and_is_no_denial() {
        let (prompt, tmux, z, _, _) = routed("unclear-ends", 2);

        tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);
        tmux.set("socket.list-clients", "", 1);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::NoTerminal);
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_reply_after_a_failed_look_at_the_meta_session_is_asked_again() {
        for (reply, then, expected) in [
            ("allow", "deny", Answer::Denied),
            ("deny", "allow", Answer::Allowed),
        ] {
            let (prompt, tmux, z, _, _) = routed(&format!("unclear-{reply}"), 20);

            tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

            let answer = thread::scope(|s| {
                s.spawn(|| {
                    let (mut stream, _) = tmux.question();

                    tmux.set("socket.list-clients", "", 1);
                    stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
                    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                    thread::sleep(Duration::from_millis(1500));
                    assert_eq!(tmux.showings(), 1);
                    tmux.set("socket.list-clients", "", 0);
                    assert!(wait_until(|| tmux.showings() == 2, 10));
                    tmux.answer(then);
                });

                prompt.ask(&[], "run?", &|| true)
            });

            assert_eq!(answer, expected, "{reply}");
            assert_eq!(tmux.showings(), 2);
            assert!(z.args().is_empty());
        }
    }

    #[test]
    fn a_denial_while_the_prompt_moves_after_a_failed_look_is_asked_again() {
        let (prompt, tmux, z, _, _) = routed("unclear-moving", 20);

        tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

        let answer = thread::scope(|s| {
            s.spawn(|| {
                let (mut stream, _) = tmux.question();

                tmux.set("socket.list-clients", "", 1);
                tmux.set("list-clients", "", 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                stream.write_all(b"deny\n").unwrap();
                drop(stream);
                tmux.set("socket.list-clients", "", 0);
                tmux.set("list-clients", "1 9999999999 7 $0 /dev/pts/7\n", 0);
                assert!(wait_until(|| tmux.showings() == 2, 10));
                tmux.answer("allow");
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_reply_after_a_new_meta_client_came_and_left_is_asked_again() {
        let (prompt, tmux, z, _, _) = routed("came-and-left", 30);
        // The last call of each look asks where the clients of the prompt's own server are.
        let looks = || {
            tmux.calls()
                .iter()
                .filter(|call| call[..2] == ["list-clients", "-f"])
                .count()
        };

        tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

        let answer = thread::scope(|s| {
            s.spawn(|| {
                let (mut stream, _) = tmux.question();

                // Its own server fails throughout, so no look can tell where the prompt is.
                tmux.set("list-clients", "", 1);
                tmux.set("socket.list-clients", "1 9999999999 7 $0 /dev/pts/7\n", 0);

                let before = looks();

                assert!(wait_until(|| looks() >= before + 2, 10));
                // Into the second between two looks, so that none sees only a part of the change.
                thread::sleep(Duration::from_millis(300));
                assert_eq!(tmux.showings(), 1);
                tmux.set("socket.list-clients", "", 0);
                tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);
                stream.write_all(b"allow\n").unwrap();
                assert!(wait_until(|| tmux.showings() == 2, 10));
                tmux.answer("deny");
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Denied);
        assert_eq!(tmux.showings(), 2);
        assert!(z.args().is_empty());
    }

    #[test]
    fn an_approval_on_the_meta_pane_counts_when_the_childs_own_server_fails() {
        let (prompt, tmux, z, _, _) = routed("own-fails", 20);
        let answer = thread::scope(|s| {
            s.spawn(|| {
                let (mut stream, _) = tmux.question();

                tmux.set("list-clients", "", 1);
                stream.write_all(b"allow\n").unwrap();
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(tmux.showings(), 1);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_childs_prompt_is_shown_again_with_the_lock_of_a_meta_session_that_starts() {
        let (prompt, tmux, z, socket, display) = routed("meta-starts", 20);
        let meta_lock = socket.with_file_name("88.5.lock");

        fs::remove_file(&display).unwrap();
        tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

        let answer = thread::scope(|s| {
            s.spawn(|| {
                let (mut stream, _) = tmux.question();

                assert!(!meta_lock.exists());
                write_display_file(&display, &format!("{META},88,0\n%5\n"));
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                drop(stream);
                assert!(wait_until(|| tmux.showings() == 2, 10));

                let (mut stream, _) = tmux.question();

                assert!(!wait_lock_free(&meta_lock));
                stream.write_all(b"allow\n").unwrap();
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(tmux.showings(), 2);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_reply_a_new_meta_client_may_have_typed_through_the_view_is_asked_again() {
        for (reply, then, expected) in [
            ("allow", "deny", Answer::Denied),
            ("deny", "allow", Answer::Allowed),
        ] {
            let (prompt, tmux, z, _, _) = routed(&format!("view-{reply}"), 20);

            tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);

            let answer = thread::scope(|s| {
                s.spawn(|| {
                    let (mut stream, _) = tmux.question();

                    tmux.set(
                        "socket.list-clients",
                        "1 1 5 $0 /dev/pts/5\n1 9999999999 7 $0 /dev/pts/7\n",
                        0,
                    );
                    stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
                    assert!(wait_until(|| tmux.showings() == 2, 10));
                    tmux.answer(then);
                });

                prompt.ask(&[], "run?", &|| true)
            });

            assert_eq!(answer, expected, "{reply}");
            assert!(tmux.calls().contains(&on(
                META,
                &["switch-client", "-c", "/dev/pts/7", "-t", "$1"]
            )));
            assert!(z.args().is_empty());
        }
    }

    #[test]
    fn a_moved_prompt_queues_beyond_the_floor_of_a_new_one() {
        let (prompt, tmux, z, socket, _) = routed("moved-queues", 12);
        let held = hold(&socket.with_file_name("77.3.lock"));
        let start = Instant::now();
        let answer = thread::scope(|s| {
            s.spawn(|| {
                let (mut stream, _) = tmux.question();

                tmux.set("list-clients", "1 9999999999 9 $0 /dev/pts/9\n", 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                drop(stream);
                // The floor of a new prompt is at 6 seconds.
                thread::sleep(Duration::from_millis(7500).saturating_sub(start.elapsed()));
                assert_eq!(tmux.showings(), 1);
                drop(held);
                assert!(wait_until(|| tmux.showings() == 2, 10));
                tmux.answer("allow");
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_child_shown_in_a_meta_session_that_ends_waits_without_a_dialog() {
        let (prompt, tmux, z, _, display) = routed("meta-ends", 6);
        let answer = thread::scope(|s| {
            s.spawn(|| {
                let (stream, _) = tmux.question();

                fs::remove_file(&display).unwrap();
                tmux.set("socket.list-clients", "", 1);
                drop(stream);
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::NoTerminal);
        assert_eq!(tmux.showings(), 1);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_follows_a_rewritten_display_file() {
        let (prompt, tmux, z, _, display) = routed("rewritten", 5);
        let ask = || {
            thread::scope(|s| {
                let program = s.spawn(|| tmux.answer("allow"));

                (prompt.ask(&[], "run?", &|| true), program.join().unwrap())
            })
        };

        assert_eq!(ask().0, Answer::Allowed);

        let first = tmux.calls().len();

        write_display_file(&display, "/run/new.sock,99,0\n%6\n");
        tmux.set("socket.display-message", "99 %6\n", 0);

        assert_eq!(ask().0, Answer::Allowed);

        let calls = tmux.calls();
        let second = &calls[first..];

        assert_eq!(
            second[1],
            on(
                "/run/new.sock",
                &["display-message", "-p", "-t", "%6", "#{pid} #{pane_id}"]
            )
        );
        assert_eq!(
            second[2][..5],
            on("/run/new.sock", &["list-clients", "-t", "%6"])
        );
        assert_eq!(second[3][..4], ["capture-pane", "-p", "-t", "%3"]);
        assert!(
            second[4..]
                .iter()
                .filter(|call| call[0] != "list-clients")
                .all(|call| call[..2] == ["-S", "/run/new.sock"])
        );
        assert!(z.args().is_empty());
    }
}
