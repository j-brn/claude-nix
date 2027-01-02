//! The pushes the user approved in advance for a jail or a task: what a session may ask for, the
//! question the host prompt shows, and the file that counts what is left.

use std::fmt::{self, Display, Formatter};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use host_service::{boottime, private_dir, wrap_words};
use nix::fcntl::{Flock, FlockArg};

use crate::peer::ROW;
use crate::push::is_branch;
use crate::relay::{is_path, number};

const MAX_ENTRIES: usize = 8;
const MAX_PUSHES: u64 = 9;
const MAX_MINUTES: u64 = 24 * 60;
const INDENT: &str = "\n  ";

/// What happens to a push or login that is not approved in advance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The user is at the machine and is asked.
    Attended,
    /// The user answers no prompt, so it is refused.
    Away,
}

impl Mode {
    fn parse(word: &str) -> Option<Self> {
        match word {
            "attended" => Some(Self::Attended),
            "away" => Some(Self::Away),
            _ => None,
        }
    }
}

impl Display for Mode {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Attended => "attended",
            Self::Away => "away",
        })
    }
}

/// The pushes an entry still approves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Left {
    /// One push that creates the branch.
    New,
    /// This many pushes to the existing branch. A used [`Left::New`] leaves 0.
    Updates(u64),
}

impl Left {
    fn parse(text: &str) -> Option<Self> {
        if text == "new" {
            return Some(Self::New);
        }

        number(text).filter(|&n| n <= MAX_PUSHES).map(Self::Updates)
    }

    fn after_push(self, creates: bool) -> Option<Self> {
        match self {
            Self::New => creates.then_some(Self::Updates(0)),
            Self::Updates(n) if !creates => n.checked_sub(1).map(Self::Updates),
            Self::Updates(_) => None,
        }
    }
}

impl Display for Left {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::New => f.write_str("new"),
            Self::Updates(n) => write!(f, "{n}"),
        }
    }
}

/// The pushes to one branch of a repository, whose host is named as in the known hosts.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    host: String,
    path: String,
    branch: String,
    left: Left,
}

impl Entry {
    fn parse([host, path, branch, left]: [&str; 4]) -> Option<Self> {
        let left = Left::parse(left)?;

        (is_path(path) && is_branch(branch)).then(|| Self {
            host: host.into(),
            path: path.into(),
            branch: branch.into(),
            left,
        })
    }

    fn is_for(&self, host: &str, path: &str, branch: &str) -> bool {
        self.host == host && self.path == path && self.branch == branch
    }

    // Rows that go on are indented, so none passes for the start of another entry.
    fn rows(&self) -> String {
        let Self {
            host,
            path,
            branch,
            left,
        } = self;
        let pushes = match left {
            Left::New => "1 push that creates the branch".into(),
            Left::Updates(1) => "1 push".into(),
            Left::Updates(n) => format!("{n} pushes"),
        };
        let entry = format!("{pushes}: {host} {path} {branch}");

        wrap_words(&entry, ROW + 1 - INDENT.len()).replace('\n', INDENT)
    }
}

impl Display for Entry {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let Self {
            host,
            path,
            branch,
            left,
        } = self;

        write!(f, "{host} {path} {branch} {left}")
    }
}

/// What a session asks the user to approve.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Request {
    mode: Mode,
    minutes: u64,
    entries: Vec<Entry>,
}

impl Request {
    /// The request in `args`, `attended|away <minutes> (<host> <path> <branch> <pushes>|new)...`,
    /// or `None` when it breaks a limit, repeats a branch with two numbers or two `new`, names a
    /// host that is not in `hosts` or has a `new` without `allows_new`.
    pub(crate) fn parse(
        args: &[&str],
        hosts: &[(Vec<u8>, String)],
        allows_new: bool,
    ) -> Option<Self> {
        let [mode, minutes, fields @ ..] = args else {
            return None;
        };
        let mode = Mode::parse(mode)?;
        let minutes = number(minutes).filter(|n| (1..=MAX_MINUTES).contains(n))?;
        let (fields, []) = fields.as_chunks() else {
            return None;
        };

        if fields.len() > MAX_ENTRIES {
            return None;
        }

        let entries: Vec<Entry> = fields
            .iter()
            .map(|&fields| Entry::parse(fields))
            .collect::<Option<_>>()?;
        let valid = entries.iter().enumerate().all(|(i, entry)| {
            let is_new = entry.left == Left::New;

            entry.left != Left::Updates(0)
                && (allows_new || !is_new)
                && hosts.iter().any(|(_, name)| *name == entry.host)
                && !entries[..i].iter().any(|other| {
                    other.is_for(&entry.host, &entry.path, &entry.branch)
                        && (other.left == Left::New) == is_new
                })
        });

        valid.then_some(Self {
            mode,
            minutes,
            entries,
        })
    }

    /// Whether it asks for no push, so there is nothing to ask the user.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Display for Request {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{} {}min", self.mode, self.minutes)?;

        for entry in &self.entries {
            write!(f, " {entry}")?;
        }

        Ok(())
    }
}

/// What the file holds: the deadline in seconds since boot and the mode, then the entries, one per
/// line.
struct Grant {
    deadline: u64,
    mode: Mode,
    entries: Vec<Entry>,
}

impl Grant {
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let (deadline, mode) = lines.next()?.split_once(' ')?;
        let (deadline, mode) = (number(deadline)?, Mode::parse(mode)?);
        let entries = lines
            .map(|line| {
                let fields: Vec<&str> = line.split(' ').collect();

                Entry::parse(fields.try_into().ok()?)
            })
            .collect::<Option<_>>()?;

        Some(Self {
            deadline,
            mode,
            entries,
        })
    }
}

impl Display for Grant {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        writeln!(f, "{} {}", self.deadline, self.mode)?;

        for entry in &self.entries {
            writeln!(f, "{entry}")?;
        }

        Ok(())
    }
}

/// The grant of a scope, in a file named after the task id, or after the unit of a jail outside
/// a task. The filters of all jails of a task share the file.
pub(crate) struct Grants {
    file: PathBuf,
}

impl Grants {
    pub(crate) fn new(file: PathBuf) -> Self {
        Self { file }
    }

    /// The mode of the grant, also of one that is expired or used up, or `None` without a grant.
    /// One that is unreadable or malformed counts as [`Mode::Away`].
    pub(crate) fn mode(&self) -> Option<Mode> {
        if let Ok(text) = fs::read_to_string(&self.file) {
            return Some(Grant::parse(&text).map_or(Mode::Away, |grant| grant.mode));
        }

        match fs::symlink_metadata(&self.file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            _ => Some(Mode::Away),
        }
    }

    /// Whether the grant is that of the jail `unit` alone, not of a task.
    pub(crate) fn is_of_jail(&self, unit: &str) -> bool {
        self.file.file_name().is_some_and(|name| name == unit)
    }

    /// Whether the grant has a push left to any branch of the repository `path` on `host`.
    pub(crate) fn has_push(&self, host: &str, path: &str) -> bool {
        self.current().is_ok_and(|grant| {
            grant.entries.iter().any(|entry| {
                entry.host == host && entry.path == path && entry.left != Left::Updates(0)
            })
        })
    }

    /// Checks that the grant names a branch of the repository `path` on `host`, with or without a
    /// push left. Only [`Grants::use_push`] approves a push.
    ///
    /// # Errors
    ///
    /// Fails with the reason when it does not.
    pub(crate) fn covers(&self, host: &str, path: &str) -> io::Result<()> {
        self.current()?
            .entries
            .iter()
            .any(|entry| entry.host == host && entry.path == path)
            .then_some(())
            .ok_or_else(|| io::Error::other("the grant does not name the repository"))
    }

    /// Counts one push to `branch` of the repository `path` on `host`, which `creates` the branch or
    /// updates it. The push is approved only when this succeeds, and the lower count is in the file
    /// by then.
    ///
    /// # Errors
    ///
    /// Fails when the grant has no such push left or the count cannot be written.
    pub(crate) fn use_push(
        &self,
        host: &str,
        path: &str,
        branch: &str,
        creates: bool,
    ) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut grant = self.current()?;

        grant
            .entries
            .iter_mut()
            .filter(|entry| entry.is_for(host, path, branch))
            .find_map(|entry| {
                entry.left = entry.left.after_push(creates)?;

                Some(())
            })
            .ok_or_else(|| {
                io::Error::other(if creates {
                    "no push left that creates this branch"
                } else {
                    "no push left for this branch"
                })
            })?;

        self.replace(&grant)
    }

    /// The question whether to approve `request`, for the scope or, when that is the jail `unit`,
    /// for the jail in `git_root`.
    pub(crate) fn question(&self, request: &Request, unit: &str, git_root: &str) -> String {
        let who = if self.is_of_jail(unit) {
            format!("Claude jail {unit} in {git_root} asks")
        } else {
            let task = self.file.file_name().unwrap_or_default().to_string_lossy();

            format!("Claude task {task} and its child sessions ask")
        };
        let sentence = format!(
            "{who} to push for {} min without another prompt:",
            request.minutes
        );
        let mut rows = vec![wrap_words(&sentence, ROW)];

        rows.extend(request.entries.iter().map(Entry::rows));
        rows.push("The host cannot tell a force push from a fast-forward.".into());
        rows.push(
            match request.mode {
                Mode::Attended => "Everything else still asks.",
                Mode::Away => "Everything else is refused until /back.",
            }
            .into(),
        );

        rows.join("\n")
    }

    /// Grants the approved `request`, whose time starts now, in place of any earlier grant.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be written; an earlier grant is still there then.
    pub(crate) fn write(&self, request: Request) -> io::Result<()> {
        let _lock = self.lock()?;

        self.replace(&Grant {
            deadline: boottime().as_secs() + request.minutes * 60,
            mode: request.mode,
            entries: request.entries,
        })
    }

    /// Removes the grant if there is one.
    ///
    /// # Errors
    ///
    /// Fails when the grant may still be there.
    pub(crate) fn remove(&self) -> io::Result<()> {
        let _lock = self.lock()?;

        match fs::remove_file(&self.file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn current(&self) -> io::Result<Grant> {
        let text = fs::read_to_string(&self.file)
            .map_err(|e| io::Error::other(format!("the grant is unreadable: {e}")))?;
        let grant =
            Grant::parse(&text).ok_or_else(|| io::Error::other("the grant is malformed"))?;

        if boottime().as_secs() >= grant.deadline {
            return Err(io::Error::other("the grant has expired"));
        }

        Ok(grant)
    }

    // One lock for all scopes. Its file stays, since a waiter could hold the lock of a removed one
    // while the next process locks a new one.
    fn lock(&self) -> io::Result<Flock<File>> {
        if !self.file.parent().is_some_and(private_dir) {
            return Err(io::Error::other("the grants need a private directory"));
        }

        let file = private_file(&self.file.with_file_name(".lock"))?;

        Flock::lock(file, FlockArg::LockExclusive).map_err(|(_, e)| e.into())
    }

    // Under the lock, so all scopes can use one name for the unfinished file.
    fn replace(&self, grant: &Grant) -> io::Result<()> {
        let unfinished = self.file.with_file_name(".unfinished");

        private_file(&unfinished)?.write_all(grant.to_string().as_bytes())?;
        fs::rename(&unfinished, &self.file)
    }
}

fn private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Barrier;
    use std::thread;

    use test_support::unique;

    use super::*;

    const HOST: &str = "[git.example.com]:222";
    const UNIT: &str = "claude-jail-4194304";

    struct Fixture {
        dir: PathBuf,
        grants: Grants,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(unique("ssh-filter-grant"));

            // A run that died before its drop may have left it, under a pid now reused.
            let _ = fs::remove_dir_all(&dir);

            Self {
                grants: Grants::new(dir.join("task-1230-0547")),
                dir,
            }
        }

        fn granted(pushes: &str) -> Self {
            let f = Self::new();

            f.grants
                .write(request(&[HOST, "o/r.git", "main", pushes]).unwrap())
                .unwrap();
            f
        }

        fn holding(content: impl AsRef<[u8]>) -> Self {
            let f = Self::granted("1");

            fs::write(&f.grants.file, content).unwrap();
            f
        }

        fn text(&self) -> String {
            fs::read_to_string(&self.grants.file).unwrap()
        }

        fn approves_nothing(&self) -> bool {
            !self.grants.has_push(HOST, "o/r.git")
                && self.grants.covers(HOST, "o/r.git").is_err()
                && self
                    .grants
                    .use_push(HOST, "o/r.git", "main", false)
                    .is_err()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // A directory left behind harms no other test.
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn parse(args: &[&str]) -> Option<Request> {
        let hosts = [HOST, "git.example.com", &"h".repeat(ROW), &"h".repeat(75)]
            .map(|name| (Vec::new(), name.to_owned()));

        Request::parse(args, &hosts, true)
    }

    fn request(entries: &[&str]) -> Option<Request> {
        parse(&[&["away", "1440"], entries].concat())
    }

    #[test]
    fn a_push_is_approved_only_for_its_host_path_and_branch_until_used_up() {
        let f = Fixture::granted("2");

        for (host, path, branch) in [
            ("git.example.com", "o/r.git", "main"),
            (HOST, "/o/r.git", "main"),
            (HOST, "o/r.git", "next"),
        ] {
            assert!(f.grants.use_push(host, path, branch, false).is_err());
        }
        assert!(f.grants.covers("git.example.com", "o/r.git").is_err());
        assert!(f.grants.covers(HOST, "/o/r.git").is_err());

        for left in [1, 0] {
            f.grants.use_push(HOST, "o/r.git", "main", false).unwrap();
            assert!(
                f.text()
                    .ends_with(&format!("\n{HOST} o/r.git main {left}\n"))
            );
        }

        let e = f
            .grants
            .use_push(HOST, "o/r.git", "main", false)
            .unwrap_err();

        assert_eq!(e.to_string(), "no push left for this branch");
        // A dry run still passes.
        assert!(f.grants.covers(HOST, "o/r.git").is_ok());
        assert!(!f.grants.has_push(HOST, "o/r.git"));
    }

    #[test]
    fn a_new_entry_approves_one_creation_and_a_number_only_updates() {
        let f = Fixture::new();
        let main = [HOST, "o/r.git", "main"];
        let use_push = |creates| f.grants.use_push(HOST, "o/r.git", "main", creates);

        f.grants
            .write(request(&[&main[..], &["new"], &main, &["1"]].concat()).unwrap())
            .unwrap();

        use_push(true).unwrap();
        assert!(
            f.text()
                .ends_with(&format!("\n{HOST} o/r.git main 0\n{HOST} o/r.git main 1\n"))
        );
        assert_eq!(
            use_push(true).unwrap_err().to_string(),
            "no push left that creates this branch"
        );
        assert!(f.grants.has_push(HOST, "o/r.git"));
        use_push(false).unwrap();
        assert!(use_push(false).is_err());
        assert!(!f.grants.has_push(HOST, "o/r.git"));
        // The push that used the last one goes on.
        assert!(f.grants.covers(HOST, "o/r.git").is_ok());

        for (left, creates) in [("new", false), ("1", true)] {
            let f = Fixture::granted(left);

            assert!(f.grants.use_push(HOST, "o/r.git", "main", creates).is_err());
            assert!(f.grants.has_push(HOST, "o/r.git"));
        }
    }

    #[test]
    fn the_last_push_is_approved_once() {
        for _ in 0..50 {
            let f = Fixture::granted("1");
            let start = Barrier::new(2);
            let push = || {
                let grants = Grants::new(f.grants.file.clone());

                start.wait();
                grants.use_push(HOST, "o/r.git", "main", false).is_ok()
            };
            let approved = thread::scope(|scope| {
                let other = scope.spawn(push);

                [push(), other.join().unwrap()]
            });

            assert_ne!(approved[0], approved[1]);
        }
    }

    #[test]
    fn a_push_whose_count_cannot_be_written_is_refused() {
        let f = Fixture::granted("1");
        let before = f.text();

        fs::create_dir(f.dir.join(".unfinished")).unwrap();

        assert!(f.grants.use_push(HOST, "o/r.git", "main", false).is_err());
        assert_eq!(f.text(), before);
    }

    #[test]
    fn an_expired_or_malformed_grant_approves_nothing_and_a_malformed_one_is_away() {
        let later = boottime().as_secs() + 600;
        let entry = format!("{HOST} o/r.git main 1");

        assert!(!Fixture::holding(format!("{later} away\n{entry}\n")).approves_nothing());

        for (content, mode) in [
            (format!("1 away\n{entry}\n"), Mode::Away),
            (format!("1 attended\n{entry}\n"), Mode::Attended),
            (format!("{later} away\n"), Mode::Away),
            (format!("{later} attended\n"), Mode::Attended),
        ] {
            let f = Fixture::holding(&content);

            assert!(f.approves_nothing(), "{content}");
            assert_eq!(f.grants.mode(), Some(mode), "{content}");
        }

        for content in [
            String::new(),
            format!("{later}\n{entry}\n"),
            format!("{entry}\n"),
            format!("x attended\n{entry}\n"),
            format!("{later} \n{entry}\n"),
            format!("{later} Attended\n{entry}\n"),
            format!("{later}  attended\n{entry}\n"),
            format!("{later} attended away\n{entry}\n"),
            format!("{later} attended\n\n{entry}\n"),
            format!("{later} attended\n{entry}\n{HOST} o/r.git next\n"),
            format!("{later} attended\n{entry} 1\n"),
            format!("{later} attended\n{entry}0\n"),
            format!("+{later} attended\n{entry}\n"),
            format!("{later} attended\n{entry}\n{HOST} o/r.git a..b 1\n"),
        ]
        .map(String::into_bytes)
        .into_iter()
        .chain([b"\xff".to_vec()])
        {
            let f = Fixture::holding(&content);

            assert!(f.approves_nothing(), "{content:?}");
            assert_eq!(f.grants.mode(), Some(Mode::Away), "{content:?}");
        }

        for (content, reason) in [
            (format!("1 away\n{entry}\n"), "the grant has expired"),
            ("x\n".into(), "the grant is malformed"),
        ] {
            let e = Fixture::holding(content)
                .grants
                .use_push(HOST, "o/r.git", "main", false)
                .unwrap_err();

            assert_eq!(e.to_string(), reason);
        }

        let unreadable = Fixture::granted("1");

        fs::remove_file(&unreadable.grants.file).unwrap();
        fs::create_dir(&unreadable.grants.file).unwrap();
        assert!(unreadable.approves_nothing());
        assert_eq!(unreadable.grants.mode(), Some(Mode::Away));
    }

    #[test]
    fn a_grant_is_private_and_goes_when_removed() {
        let f = Fixture::new();

        assert_eq!(f.grants.mode(), None);
        assert!(f.grants.use_push(HOST, "o/r.git", "main", false).is_err());
        f.grants.remove().unwrap();

        let earliest = boottime().as_secs() + 1440 * 60;

        f.grants.write(request(&[]).unwrap()).unwrap();

        let deadline = f.text().strip_suffix(" away\n").unwrap().parse().unwrap();

        assert!((earliest..earliest + 60).contains(&deadline));
        assert!(f.approves_nothing());

        for (path, mode) in [
            (&f.dir, 0o700),
            (&f.grants.file, 0o600),
            (&f.dir.join(".lock"), 0o600),
        ] {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                mode
            );
        }

        f.grants.remove().unwrap();
        assert_eq!(f.grants.mode(), None);
        assert!(f.dir.join(".lock").exists());
    }

    #[test]
    fn a_directory_open_to_others_is_refused() {
        let f = Fixture::granted("1");

        fs::set_permissions(&f.dir, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(f.grants.use_push(HOST, "o/r.git", "main", false).is_err());
        assert!(f.grants.write(request(&[]).unwrap()).is_err());
    }

    #[test]
    fn a_request_keeps_its_limits() {
        let entry = [HOST, "o/r.git", "main", "1"];
        let branches: Vec<String> = (0..9).map(|i| format!("b{i}")).collect();
        let entries: Vec<&str> = branches
            .iter()
            .flat_map(|branch| [HOST, "o/r.git", branch, "9"])
            .collect();

        assert!(request(&[]).unwrap().is_empty());
        assert!(!request(&entry).unwrap().is_empty());
        assert!(request(&entries[..32]).is_some());
        assert_eq!(request(&entries), None);
        assert_eq!(request(&entry[..3]), None);
        assert_eq!(request(&[entry, entry].concat()), None);

        let new = [HOST, "o/r.git", "main", "new"];
        let args = [&["attended", "1"], &new[..]].concat();
        let hosts = [(Vec::new(), HOST.to_owned())];

        assert!(request(&[entry, new].concat()).is_some());
        assert_eq!(request(&[new, entry, new].concat()), None);
        assert!(Request::parse(&args, &hosts, true).is_some());
        assert_eq!(Request::parse(&args, &hosts, false), None);

        for minutes in ["0", "1441", "-1", "+5", "", "x", "1.5"] {
            assert_eq!(parse(&["attended", minutes]), None, "{minutes}");
        }
        assert!(parse(&["attended", "1"]).is_some());

        for args in [&[][..], &["away"], &["revoke"], &["request", "1"], &["1"]] {
            assert_eq!(parse(args), None, "{args:?}");
        }

        for (i, value) in [
            (0, "other.example.com"),
            (0, "git.example.com:222"),
            (0, ""),
            (1, ""),
            (1, "-r.git"),
            (1, "o/r .git"),
            (1, "o/r\n.git"),
            (2, ""),
            (2, "-x"),
            (2, "a..b"),
            (2, "a b"),
            (2, "a\nb"),
            (3, "0"),
            (3, "10"),
            (3, "-1"),
            (3, "+1"),
            (3, "x"),
            (3, "New"),
        ] {
            let mut entry = entry;

            entry[i] = value;
            assert_eq!(request(&entry), None, "{entry:?}");
        }
    }

    #[test]
    fn the_question_names_the_scope_the_time_and_every_entry() {
        let entries = [
            HOST,
            "o/r.git",
            "main",
            "1",
            "git.example.com",
            "/p",
            "a/b",
            "3",
            HOST,
            "o/r.git",
            "x",
            "new",
        ];
        let rows = "1 push: [git.example.com]:222 o/r.git main\n\
                    3 pushes: git.example.com /p a/b\n\
                    1 push that creates the branch: [git.example.com]:222 o/r.git x\n\
                    The host cannot tell a force push from a fast-forward.";

        for (scope, mode, last, sentence) in [
            (
                "task-1230-0547",
                "away",
                "Everything else is refused until /back.",
                "Claude task task-1230-0547 and its child sessions ask to push for 1440 min\n\
                 without another prompt:",
            ),
            (
                UNIT,
                "attended",
                "Everything else still asks.",
                "Claude jail claude-jail-4194304 in /r asks to push for 1440 min without\n\
                 another prompt:",
            ),
        ] {
            let request = parse(&[&[mode, "1440"], &entries[..]].concat()).unwrap();

            assert_eq!(
                Grants::new(Path::new("/g").join(scope)).question(&request, UNIT, "/r"),
                format!("{sentence}\n{rows}\n{last}")
            );
        }
    }

    #[test]
    fn a_question_shows_every_character_of_an_entry() {
        let (path, branch) = ("p".repeat(4000), "b".repeat(200));
        let host = "h".repeat(ROW + 1);
        let hosts = [(Vec::new(), host.clone())];
        let branches: Vec<String> = (0..8).map(|i| format!("{branch}{i}")).collect();
        let fields: Vec<&str> = branches
            .iter()
            .flat_map(|branch| [&*host, &*path, &**branch, "9"])
            .collect();
        let request =
            Request::parse(&[&["away", "1440"], &*fields].concat(), &hosts, false).unwrap();
        let text = Grants::new("/g/task-1230-0547".into()).question(&request, UNIT, "/r");
        let entries = text
            .split_once("prompt:\n")
            .unwrap()
            .1
            .split_once("\nThe host cannot")
            .unwrap()
            .0;

        assert!(text.lines().all(|row| row.len() <= ROW), "{text}");

        let shown: Vec<String> = entries
            .replace("\n  ", "")
            .lines()
            .map(|entry| entry.replace(' ', ""))
            .collect();
        let expected: Vec<String> = branches
            .iter()
            .map(|branch| format!("9pushes:{host}{path}{branch}"))
            .collect();

        assert_eq!(shown, expected);
    }
}
