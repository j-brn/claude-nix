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
use crate::relay::is_path;

const MAX_ENTRIES: usize = 8;
const MAX_PUSHES: u64 = 9;
const MAX_MINUTES: u64 = 24 * 60;
// Of the 22 rows inside the border at 80x24, an origin title with a blank, a blank, two choices,
// the key hint, the countdown and the wait line leave these.
const PROMPT_ROWS: usize = 14;

/// The pushes to one branch of a repository, whose host is named as in the known hosts.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    host: String,
    path: String,
    branch: String,
    pushes: u64,
}

impl Entry {
    fn parse([host, path, branch, pushes]: [&str; 4]) -> Option<Self> {
        let pushes = pushes.parse().ok().filter(|&n| n <= MAX_PUSHES)?;

        (is_path(path) && is_branch(branch)).then(|| Self {
            host: host.into(),
            path: path.into(),
            branch: branch.into(),
            pushes,
        })
    }

    fn is_for(&self, host: &str, path: &str, branch: &str) -> bool {
        self.host == host && self.path == path && self.branch == branch
    }

    // Broken only at spaces, which no field holds. No path or branch holds a colon, so a row that
    // goes on cannot pass for the start of another entry.
    fn rows(&self) -> Option<String> {
        let Self {
            host,
            path,
            branch,
            pushes,
        } = self;
        let es = if *pushes == 1 { "" } else { "es" };

        [host, path, branch]
            .iter()
            .all(|field| field.len() <= ROW)
            .then(|| wrap_words(&format!("{pushes} push{es}: {host} {path} {branch}"), ROW))
    }
}

/// What a session asks the user to approve.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Request {
    minutes: u64,
    entries: Vec<Entry>,
}

impl Request {
    /// The request in `args`, `request <minutes> (<host> <path> <branch> <pushes>)...`, or `None`
    /// when it breaks a limit, repeats a branch or names a host that is not in `hosts`.
    pub(crate) fn parse(args: &[&str], hosts: &[(Vec<u8>, String)]) -> Option<Self> {
        let ["request", minutes, fields @ ..] = args else {
            return None;
        };
        let minutes = minutes
            .parse()
            .ok()
            .filter(|n| (1..=MAX_MINUTES).contains(n))?;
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
            entry.pushes > 0
                && hosts.iter().any(|(_, name)| *name == entry.host)
                && !entries[..i]
                    .iter()
                    .any(|other| other.is_for(&entry.host, &entry.path, &entry.branch))
        });

        valid.then_some(Self { minutes, entries })
    }

    /// Whether it asks for no push, so there is nothing to ask the user.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// What the file holds: the deadline in seconds since boot, then the entries, one per line.
struct Grant {
    deadline: u64,
    entries: Vec<Entry>,
}

impl Grant {
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let deadline = lines.next()?.parse().ok()?;
        let entries = lines
            .map(|line| {
                let fields: Vec<&str> = line.split(' ').collect();

                Entry::parse(fields.try_into().ok()?)
            })
            .collect::<Option<_>>()?;

        Some(Self { deadline, entries })
    }
}

impl Display for Grant {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        writeln!(f, "{}", self.deadline)?;

        for entry in &self.entries {
            writeln!(
                f,
                "{} {} {} {}",
                entry.host, entry.path, entry.branch, entry.pushes
            )?;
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

    /// Whether there is a grant in any state: expired, used up and unreadable ones count.
    pub(crate) fn is_present(&self) -> bool {
        !matches!(fs::symlink_metadata(&self.file), Err(e) if e.kind() == io::ErrorKind::NotFound)
    }

    /// Whether some branch of the repository `path` on `host` has a push left. Only
    /// [`Grants::use_push`] approves one.
    pub(crate) fn covers(&self, host: &str, path: &str) -> bool {
        self.current().is_some_and(|grant| {
            grant
                .entries
                .iter()
                .any(|entry| entry.host == host && entry.path == path && entry.pushes > 0)
        })
    }

    /// Counts one push to `branch` of the repository `path` on `host`. The push is approved only
    /// when this succeeds, and the lower count is in the file by then.
    ///
    /// # Errors
    ///
    /// Fails when the grant has no such push left or the count cannot be written.
    pub(crate) fn use_push(&self, host: &str, path: &str, branch: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut grant = self
            .current()
            .ok_or_else(|| io::Error::other("no valid grant"))?;
        let entry = grant
            .entries
            .iter_mut()
            .find(|entry| entry.is_for(host, path, branch) && entry.pushes > 0)
            .ok_or_else(|| io::Error::other("no push left for this branch"))?;

        entry.pushes -= 1;

        self.replace(&grant)
    }

    /// The question whether to approve `request`, for the scope or, when that is the jail `unit`,
    /// for the jail in `git_root`. `None` when an 80x24 terminal cannot show it whole.
    pub(crate) fn question(&self, request: &Request, unit: &str, git_root: &str) -> Option<String> {
        let scope = self.file.file_name()?.to_str()?;
        let who = if scope == unit {
            format!("Claude jail {unit} in {git_root} asks")
        } else {
            format!("Claude task {scope} and its child sessions ask")
        };
        let sentence = format!(
            "{who} to push for {} min without another prompt:",
            request.minutes
        );
        let mut rows = vec![wrap_words(&sentence, ROW)];

        for entry in &request.entries {
            rows.push(entry.rows()?);
        }

        rows.push("The host cannot tell a force push from a fast-forward.".into());

        let text = rows.join("\n");

        (text.lines().count() <= PROMPT_ROWS).then_some(text)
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

    fn current(&self) -> Option<Grant> {
        let text = fs::read_to_string(&self.file).ok()?;

        Grant::parse(&text).filter(|grant| boottime().as_secs() < grant.deadline)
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
            self.grants.is_present()
                && !self.grants.covers(HOST, "o/r.git")
                && self.grants.use_push(HOST, "o/r.git", "main").is_err()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn parse(args: &[&str]) -> Option<Request> {
        let hosts = [HOST, "git.example.com", &"h".repeat(ROW), &"h".repeat(75)]
            .map(|name| (Vec::new(), name.to_owned()));

        Request::parse(args, &hosts)
    }

    fn request(entries: &[&str]) -> Option<Request> {
        parse(&[&["request", "1440"], entries].concat())
    }

    #[test]
    fn a_push_is_approved_only_for_its_host_path_and_branch_until_used_up() {
        let f = Fixture::granted("2");

        for (host, path, branch) in [
            ("git.example.com", "o/r.git", "main"),
            (HOST, "/o/r.git", "main"),
            (HOST, "o/r.git", "next"),
        ] {
            assert!(f.grants.use_push(host, path, branch).is_err());
        }
        assert!(!f.grants.covers("git.example.com", "o/r.git"));
        assert!(!f.grants.covers(HOST, "/o/r.git"));

        for left in [1, 0] {
            assert!(f.grants.covers(HOST, "o/r.git"));
            f.grants.use_push(HOST, "o/r.git", "main").unwrap();
            assert!(
                f.text()
                    .ends_with(&format!("\n{HOST} o/r.git main {left}\n"))
            );
        }
        assert!(f.approves_nothing());
    }

    #[test]
    fn the_last_push_is_approved_once() {
        for _ in 0..50 {
            let f = Fixture::granted("1");
            let start = Barrier::new(2);
            let push = || {
                let grants = Grants::new(f.grants.file.clone());

                start.wait();
                grants.use_push(HOST, "o/r.git", "main").is_ok()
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

        assert!(f.grants.use_push(HOST, "o/r.git", "main").is_err());
        assert_eq!(f.text(), before);
    }

    #[test]
    fn an_expired_or_malformed_grant_is_present_and_approves_nothing() {
        let later = boottime().as_secs() + 600;
        let entry = format!("{HOST} o/r.git main 1");

        assert!(!Fixture::holding(format!("{later}\n{entry}\n")).approves_nothing());

        for content in [
            String::new(),
            format!("{}\n{entry}\n", boottime().as_secs()),
            format!("{later}\n"),
            format!("{entry}\n"),
            format!("x\n{entry}\n"),
            format!("{later}\n\n{entry}\n"),
            format!("{later}\n{entry}\n{HOST} o/r.git next\n"),
            format!("{later}\n{entry} 1\n"),
            format!("{later}\n{entry}0\n"),
            format!("{later}\n{entry}\n{HOST} o/r.git a..b 1\n"),
        ] {
            assert!(Fixture::holding(&content).approves_nothing(), "{content}");
        }
        assert!(Fixture::holding(b"\xff").approves_nothing());

        let unreadable = Fixture::granted("1");

        fs::remove_file(&unreadable.grants.file).unwrap();
        fs::create_dir(&unreadable.grants.file).unwrap();
        assert!(unreadable.approves_nothing());
    }

    #[test]
    fn a_grant_is_private_and_goes_when_removed() {
        let f = Fixture::new();

        assert!(!f.grants.is_present());
        assert!(f.grants.use_push(HOST, "o/r.git", "main").is_err());
        f.grants.remove().unwrap();

        let earliest = boottime().as_secs() + 1440 * 60;

        f.grants.write(request(&[]).unwrap()).unwrap();
        assert!((earliest..earliest + 60).contains(&f.text().trim().parse().unwrap()));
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
        assert!(!f.grants.is_present());
        assert!(f.dir.join(".lock").exists());
    }

    #[test]
    fn a_directory_open_to_others_is_refused() {
        let f = Fixture::granted("1");

        fs::set_permissions(&f.dir, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(f.grants.use_push(HOST, "o/r.git", "main").is_err());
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

        for minutes in ["0", "1441", "-1", "", "x", "1.5"] {
            assert_eq!(parse(&["request", minutes]), None, "{minutes}");
        }
        assert!(parse(&["request", "1"]).is_some());

        for args in [&[][..], &["request"], &["revoke"], &["grant", "1"]] {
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
            (3, "x"),
        ] {
            let mut entry = entry;

            entry[i] = value;
            assert_eq!(request(&entry), None, "{entry:?}");
        }
    }

    #[test]
    fn the_question_names_the_scope_the_time_and_every_entry() {
        let request = request(&[
            HOST,
            "o/r.git",
            "main",
            "1",
            "git.example.com",
            "/p",
            "a/b",
            "3",
        ])
        .unwrap();
        let rows = "1 push: [git.example.com]:222 o/r.git main\n\
                    3 pushes: git.example.com /p a/b\n\
                    The host cannot tell a force push from a fast-forward.";

        for (scope, sentence) in [
            (
                "task-1230-0547",
                "Claude task task-1230-0547 and its child sessions ask to push for 1440 min\n\
                 without another prompt:",
            ),
            (
                UNIT,
                "Claude jail claude-jail-4194304 in /r asks to push for 1440 min without\n\
                 another prompt:",
            ),
        ] {
            assert_eq!(
                Grants::new(Path::new("/g").join(scope))
                    .question(&request, UNIT, "/r")
                    .unwrap(),
                format!("{sentence}\n{rows}")
            );
        }
    }

    #[test]
    fn a_question_is_shown_whole_in_an_80_by_24_prompt_or_not_at_all() {
        let grants = Grants::new(format!("/g/{UNIT}").into());
        let root = "/".repeat(ROW);
        let question = |entries: &[[&str; 4]]| {
            grants.question(&request(entries.as_flattened()).unwrap(), UNIT, &root)
        };
        let host = "h".repeat(ROW);
        let path = "p".repeat(ROW);
        // The most entries, of which one takes the two rows that are left.
        let branches: Vec<String> = (0..8).map(|i| format!("{i}").repeat(39)).collect();
        let mut entries: Vec<[&str; 4]> = branches
            .iter()
            .map(|branch| ["git.example.com", "o/r.git", &**branch, "9"])
            .collect();

        entries[0][1] = &path;

        let text = question(&entries).unwrap();

        // An origin title and a blank, the text, a blank, two choices and the key hint, then the
        // countdown and the wait line, inside the border's 22 rows.
        assert_eq!(2 + text.lines().count() + 1 + 2 + 1 + 2, 22, "{text}");
        assert!(text.lines().all(|line| line.len() <= ROW), "{text}");

        for [host, path, branch, pushes] in &entries {
            let row = format!("{pushes} pushes: {host} {path} {branch}");

            assert!(text.replace('\n', " ").contains(&row), "{text}");
        }

        entries[1][1] = &path;
        assert_eq!(question(&entries), None);

        assert!(question(&[[&host, &path, &path, "9"]]).is_some());

        let long = "h".repeat(ROW + 1);

        for entry in [
            [&*long, "r", "b", "9"],
            [HOST, &long, "b", "9"],
            [HOST, "r", &long, "9"],
        ] {
            assert_eq!(question(&[entry]), None);
        }
    }
}
