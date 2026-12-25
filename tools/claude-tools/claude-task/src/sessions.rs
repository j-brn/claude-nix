//! The running Claude sessions, found by the sockets of their tmux servers.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{fs, thread};

use host_service::job::{Record, short_time};
use host_service::task;

use crate::files::{held, run_dir, run_root};
use crate::jobs;
use crate::list::{root_dirs, task_name};
use crate::request::slug_form;
use crate::tmux::{MAX_TMUX_OUTPUT, is_child, task_socket};

const QUERY_TIMEOUT: Duration = Duration::from_secs(2);
const WORKING: u64 = 5;
const SESSION_FORMAT: &str = "S #{pid} #{session_id} #{session_attached} #{@claude-pane} #{@task} #{session_name} #{s/\n/?/:#{?#{!=:#{@claude-name},},#{@claude-name},#{b:session_path}}}";
// A title can hold any character but a line break, which tmux drops, so it ends its line. It is cut
// so that a long one cannot fill the output and hide other panes, and by a pattern, since `=48`
// lets styles and characters without a width through.
const PANE_FORMAT: &str =
    r"P #{session_id} #{pane_id} #{pane_last_output_time} #{s/^(.{48#}).*$/\1/:pane_title}";

/// A task as the list orders and names it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Task {
    /// The task's name, or its id when it has none.
    pub(crate) label: String,
    pub(crate) id: String,
}

/// A running session. The texts are as tmux and the file system gave them, not safe to print.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Session {
    /// The task of a meta or child session.
    pub(crate) task: Option<Task>,
    /// The process id in the name of the socket; a child session has none.
    pub(crate) pid: Option<u32>,
    /// The name the launcher gave an ordinary session, the task's label or the child's session slug.
    pub(crate) name: String,
    pub(crate) socket: PathBuf,
    /// The process id of the tmux server.
    pub(crate) server: String,
    /// The number in the tmux session id.
    pub(crate) id: u32,
    pub(crate) state: String,
    pub(crate) attached: bool,
    pub(crate) title: String,
}

impl Session {
    pub(crate) fn is_child(&self) -> bool {
        self.pid.is_none()
    }

    /// The session as a tmux target on its server.
    pub(crate) fn target(&self) -> String {
        format!("${}", self.id)
    }

    /// Whether `other` is this session at another time.
    pub(crate) fn is(&self, other: &Self) -> bool {
        (&self.socket, &self.server, self.id) == (&other.socket, &other.server, other.id)
    }

    /// Whether the session is still there; only its own server is asked.
    pub(crate) fn runs(&self, tmux: &Path) -> bool {
        query(tmux, &self.socket).is_some_and(|server| {
            server
                .sessions
                .iter()
                .any(|line| (&line.server, line.id) == (&self.server, self.id))
        })
    }

    fn order(&self) -> impl Ord {
        (&self.task, self.is_child(), &self.name, self.pid)
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        let task = self.task.iter().flat_map(|task| [&task.label, &task.id]);

        [&self.name].into_iter().chain(task).map(String::as_str)
    }

    // A child is also found by its repository's name, whose dots its slug does not have.
    fn named(&self, word: &str, is: impl Fn(&str, &str) -> bool) -> bool {
        self.names().any(|name| is(name, word))
            || self.is_child() && is(&self.name, &slug_form(word))
    }
}

/// Keeps the sessions and jobs `word` names exactly, or else those it is a prefix of; `id` is the
/// id of the task that `word` names.
pub(crate) fn keep_matching(
    home: &Path,
    sessions: &mut Vec<Session>,
    jobs: &mut Vec<Record>,
    word: &str,
    id: Option<&str>,
) {
    let session_is = |session: &Session| {
        session.named(word, |name, word| name == word)
            || session.names().any(|name| Some(name) == id)
            || session.pid.is_some_and(|pid| pid.to_string() == word)
    };
    let job_is = |job: &Record| jobs::named(job, home, |name| name == word);

    if sessions.iter().any(session_is) || jobs.iter().any(job_is) {
        sessions.retain(session_is);
        jobs.retain(job_is);
    } else {
        sessions.retain(|session| session.named(word, |name, word| name.starts_with(word)));
        jobs.retain(|job| jobs::named(job, home, |name| name.starts_with(word)));
    }
}

/// The sessions whose tmux servers answer, in the order the list shows them: ordinary ones, then
/// each task's meta session before its children. With them the pids and tasks whose servers did not
/// answer in time.
pub(crate) fn running(tmux: &Path, runtime: &Path, root: &Path) -> (Vec<Session>, Vec<String>) {
    let own = own_sockets(&runtime.join("claude-tmux"));
    let tasks: Vec<String> = root_dirs(&run_root(runtime))
        .unwrap_or_default()
        .into_iter()
        .filter(|id| task::is_name(id.as_bytes()) && task_socket(runtime, id).exists())
        .collect();
    // Asked at once, so servers that hang cost one timeout together.
    let answers: Vec<Result<Vec<Session>, String>> = thread::scope(|scope| {
        let own: Vec<_> = own
            .iter()
            .map(|(pid, socket)| {
                scope.spawn(move || {
                    let server = query(tmux, socket).ok_or_else(|| format!("pid {pid}"))?;

                    Ok(own_session(&server, *pid, socket, runtime, root)
                        .into_iter()
                        .collect())
                })
            })
            .collect();
        let tasks: Vec<_> = tasks
            .iter()
            .map(|id| {
                scope.spawn(move || {
                    let task = task_of(root, id);

                    match query(tmux, &task_socket(runtime, id)) {
                        Some(server) => Ok(children(&server, &task, runtime)),
                        None => Err(format!("task {}", task.label)),
                    }
                })
            })
            .collect();

        own.into_iter()
            .chain(tasks)
            .filter_map(|answer| answer.join().ok())
            .collect()
    });
    let mut sessions = Vec::new();
    let mut silent = Vec::new();

    for answer in answers {
        match answer {
            Ok(found) => sessions.extend(found),
            Err(name) => silent.push(name),
        }
    }

    sessions.sort_by(|a, b| a.order().cmp(&b.order()));
    silent.sort();
    (sessions, silent)
}

fn own_sockets(dir: &Path) -> Vec<(u32, PathBuf)> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let pid = path.file_stem()?.to_str()?.parse().ok()?;

            (path.extension() == Some(OsStr::new("sock"))).then_some((pid, path))
        })
        .collect()
}

fn own_session(
    server: &Server,
    pid: u32,
    socket: &Path,
    runtime: &Path,
    root: &Path,
) -> Option<Session> {
    // The launcher's session started the server, so any other one shows a prompt.
    let line = server.sessions.iter().find(|line| line.id == 0)?;
    let task = line.task.as_deref().map(|id| task_of(root, id));
    let pane = server.claude_pane(line);

    Some(Session {
        name: task
            .as_ref()
            .map_or_else(|| line.claude_name.clone(), |task| task.label.clone()),
        task,
        pid: Some(pid),
        socket: socket.into(),
        server: line.server.clone(),
        id: line.id,
        state: state(
            pane_held(host_prompt::pane_lock, line, pane, runtime)
                || pane_held(host_prompt::pane_wait_lock, line, pane, runtime),
            server.age(pane),
        ),
        // While a prompt shows, the client is on its session.
        attached: server.sessions.iter().any(|line| line.attached),
        title: server.title(pane),
    })
}

fn children(server: &Server, task: &Task, runtime: &Path) -> Vec<Session> {
    let socket = task_socket(runtime, &task.id);
    let run = run_dir(runtime, &task.id);

    server
        .sessions
        .iter()
        .filter(|line| is_child(&socket, &line.name))
        .map(|line| {
            let pane = server.claude_pane(line);
            let on_pane = pane_held(host_prompt::pane_lock, line, pane, runtime);
            let prompt = on_pane
                || pane_held(host_prompt::pane_wait_lock, line, pane, runtime)
                || held(&host_prompt::session_wait_lock(&run, &line.name));

            Session {
                task: Some(task.clone()),
                pid: None,
                name: line.name.clone(),
                socket: socket.clone(),
                server: line.server.clone(),
                id: line.id,
                state: state(prompt, server.age(pane)),
                // While a prompt shows on the pane, its client is on the prompt's session.
                attached: line.attached || on_pane,
                title: server.title(pane),
            }
        })
        .collect()
}

fn task_of(root: &Path, id: &str) -> Task {
    Task {
        label: task_name(root, id).unwrap_or_else(|| id.into()),
        id: id.into(),
    }
}

fn pane_held(
    lock: fn(&Path, &str, &str) -> PathBuf,
    line: &SessionLine,
    pane: Option<u32>,
    runtime: &Path,
) -> bool {
    let dir = host_prompt::prompt_dir(runtime);

    pane.is_some_and(|pane| held(&lock(&dir, &line.server, &format!("%{pane}"))))
}

fn state(prompt: bool, age: Option<u64>) -> String {
    match age {
        _ if prompt => "prompt".into(),
        None => "idle".into(),
        Some(..=WORKING) => "working".into(),
        Some(age) => format!("idle {}", short_time(age)),
    }
}

/// What a tmux server says about its sessions and panes.
#[derive(Default)]
struct Server {
    sessions: Vec<SessionLine>,
    panes: Vec<PaneLine>,
}

struct SessionLine {
    server: String,
    id: u32,
    attached: bool,
    claude_pane: Option<u32>,
    task: Option<String>,
    name: String,
    claude_name: String,
}

struct PaneLine {
    session: u32,
    id: u32,
    last_output: Option<u64>,
    title: String,
}

// `None` when the server does not answer in time; one that refuses has no sessions.
fn query(tmux: &Path, socket: &Path) -> Option<Server> {
    host_service::wait(
        Command::new(tmux)
            .args(["-uN", "-S"])
            .arg(socket)
            .args(["list-sessions", "-F", SESSION_FORMAT, ";"])
            .args(["list-panes", "-a", "-F", PANE_FORMAT])
            .stderr(Stdio::null()),
        Instant::now() + QUERY_TIMEOUT,
        MAX_TMUX_OUTPUT,
    )
    .map(|(status, out)| {
        if status.success() {
            Server::parse(&String::from_utf8_lossy(&out))
        } else {
            Server::default()
        }
    })
}

impl Server {
    fn parse(answer: &str) -> Self {
        let mut server = Self::default();

        for line in answer.lines() {
            match line.split_once(' ') {
                Some(("S", rest)) => server.sessions.extend(SessionLine::parse(rest)),
                Some(("P", rest)) => server.panes.extend(PaneLine::parse(rest)),
                _ => {}
            }
        }

        server
    }

    fn claude_pane(&self, session: &SessionLine) -> Option<u32> {
        session.claude_pane.or_else(|| {
            self.panes
                .iter()
                .filter(|pane| pane.session == session.id)
                .map(|pane| pane.id)
                .min()
        })
    }

    fn pane(&self, id: Option<u32>) -> Option<&PaneLine> {
        self.panes.iter().find(|pane| Some(pane.id) == id)
    }

    // Seconds since the pane printed something.
    fn age(&self, pane: Option<u32>) -> Option<u64> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();

        Some(now.saturating_sub(self.pane(pane)?.last_output?))
    }

    fn title(&self, pane: Option<u32>) -> String {
        self.pane(pane)
            .map(|pane| pane.title.clone())
            .unwrap_or_default()
    }
}

impl SessionLine {
    fn parse(line: &str) -> Option<Self> {
        let [server, id, attached, pane, task, name, claude_name] =
            line.splitn(7, ' ').collect::<Vec<_>>()[..]
        else {
            return None;
        };

        Some(Self {
            server: server.into(),
            id: number(id, '$')?,
            attached: attached != "0",
            claude_pane: number(pane, '%'),
            task: Some(task)
                .filter(|task| task::is_name(task.as_bytes()))
                .map(String::from),
            name: name.into(),
            claude_name: claude_name.into(),
        })
    }
}

impl PaneLine {
    fn parse(line: &str) -> Option<Self> {
        let [session, id, last_output, title] = line.splitn(4, ' ').collect::<Vec<_>>()[..] else {
            return None;
        };

        Some(Self {
            session: number(session, '$')?,
            id: number(id, '%')?,
            last_output: last_output.parse().ok().filter(|time| *time > 0),
            title: title.into(),
        })
    }
}

fn number(id: &str, sigil: char) -> Option<u32> {
    id.strip_prefix(sigil)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::tests::record;

    fn session(task: Option<(&str, &str)>, pid: Option<u32>, name: &str) -> Session {
        Session {
            task: task.map(|(label, id)| Task {
                label: label.into(),
                id: id.into(),
            }),
            pid,
            name: name.into(),
            socket: PathBuf::new(),
            server: "1".into(),
            id: 0,
            state: String::new(),
            attached: false,
            title: String::new(),
        }
    }

    #[test]
    fn a_title_stays_in_its_line() {
        let server = Server::parse(
            "S 77 $0 1 %0  claude a b\n\
             S 77 $12 0  task-1211-1030 7 r\n\
             P $0 %0 1700000000 S 77 $9 1 %0   x /r P $0 %0 1  two  spaces \n\
             P $0 %3 0 \n\
             P $12 %4  t\n\
             P $x %5 1 t\n\
             P $1",
        );
        let sessions: Vec<_> = server
            .sessions
            .iter()
            .map(|line| {
                (
                    (line.server.as_str(), line.id, line.attached),
                    (line.claude_pane, line.task.as_deref()),
                    (line.name.as_str(), line.claude_name.as_str()),
                )
            })
            .collect();
        let panes: Vec<_> = server
            .panes
            .iter()
            .map(|pane| (pane.session, pane.id, pane.last_output, pane.title.as_str()))
            .collect();

        assert_eq!(
            sessions,
            [
                (("77", 0, true), (Some(0), None), ("claude", "a b")),
                (
                    ("77", 12, false),
                    (None, Some("task-1211-1030")),
                    ("7", "r")
                ),
            ]
        );
        assert_eq!(
            panes,
            [
                (
                    0,
                    0,
                    Some(1_700_000_000),
                    "S 77 $9 1 %0   x /r P $0 %0 1  two  spaces "
                ),
                (0, 3, None, ""),
                (12, 4, None, "t"),
            ]
        );
    }

    #[test]
    fn a_prompt_hides_the_guess_from_the_output() {
        for (prompt, age, expected) in [
            (true, Some(0), "prompt"),
            (true, None, "prompt"),
            (false, None, "idle"),
            (false, Some(0), "working"),
            (false, Some(5), "working"),
            (false, Some(6), "idle 6s"),
            (false, Some(60), "idle 1m"),
            (false, Some(7199), "idle 1h"),
            (false, Some(200_000), "idle 2d"),
        ] {
            assert_eq!(state(prompt, age), expected);
        }
    }

    #[test]
    fn an_exact_match_wins_over_a_prefix() {
        let kept = |word: &str, id: Option<&str>| -> (Vec<u32>, Vec<String>) {
            let alpha = Some(("alpha", "task-1211-1030"));
            let mut sessions = vec![
                session(None, Some(1), "app"),
                session(None, Some(12), "app-two"),
                session(None, Some(123), "app-three"),
                session(alpha, Some(4), "alpha"),
                session(alpha, None, "app-two"),
                session(Some(("task-1212-0900", "task-1212-0900")), Some(6), "x"),
                session(None, None, "lib_rs"),
                session(None, Some(7), "lib_x"),
            ];

            let mut jobs = vec![record("/c/app-two", "train"), record("/c/web", "app-th")];

            keep_matching(Path::new("/c"), &mut sessions, &mut jobs, word, id);

            (
                sessions
                    .iter()
                    .map(|session| session.pid.unwrap_or(0))
                    .collect(),
                jobs.into_iter().map(|job| job.root).collect(),
            )
        };
        let hits = |word, id| kept(word, id).0;

        assert_eq!(hits("app", None), [1]);
        assert_eq!(hits("app-", None), [12, 123, 0]);
        assert_eq!(hits("app-two", None), [12, 0]);
        assert_eq!(hits("alpha", None), [4, 0]);
        assert_eq!(hits("al", None), [4, 0]);
        assert_eq!(hits("task-1211-1030", None), [4, 0]);
        assert_eq!(hits("task-12", None), [4, 0, 6]);
        assert_eq!(hits("second-name", Some("task-1211-1030")), [4, 0]);
        assert_eq!(hits("lib.rs", None), [0]);
        assert_eq!(hits("lib.", None), [0]);
        assert_eq!(hits("12", None), [12]);
        assert_eq!(hits("2", None), [0; 0]);
        assert_eq!(hits("other", None), [0; 0]);

        let both = ["/c/app-two".to_owned(), "/c/web".into()];

        assert_eq!(kept("app", None).1, [""; 0]);
        assert_eq!(kept("app-", None), (vec![12, 123, 0], both.to_vec()));
        assert_eq!(kept("app-two", None), (vec![12, 0], both[..1].to_vec()));
        assert_eq!(kept("app-th", None), (vec![], both[1..].to_vec()));
        assert_eq!(kept("tr", None), (vec![], both[..1].to_vec()));
    }
}
