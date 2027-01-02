//! The job directory layout, records, states and log text that the job launcher, the host command
//! broker and claude-attach share.

use std::collections::HashMap;
use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::unistd::geteuid;
use serde::{Deserialize, Serialize};
use signal_hook::low_level::signal_name;

use crate::{open_regular, printable, task, wait, without_ld};

/// The directory of all jobs, relative to HOME; each has a directory of its own named by its id.
pub const ROOT: &str = ".local/state/claude-job";

/// The file in a job's directory that holds its [`Record`].
pub const RECORD: &str = "record.json";

/// The file in a job's directory that holds the output of its command, untrusted text.
pub const LOG: &str = "log";

/// The slice of the systemd user manager that holds the units of all jails, jobs included.
pub const SLICE: &str = "claude.slice";

/// What the name of every job's unit starts with; the id follows.
pub const UNIT_PREFIX: &str = "claude-job-";

/// The directory of the records of all sessions, relative to `XDG_RUNTIME_DIR`. Each has a file
/// named after its unit that holds the path of its repository, as raw bytes.
pub const SESSIONS: &str = "claude-session";

/// What the name of every session's unit starts with; the pid of its launcher follows.
pub const SESSION_PREFIX: &str = "claude-jail-";

/// The limit for [`states`] where the caller needs no shorter one.
pub const STATES_TIMEOUT: Duration = Duration::from_secs(10);

/// The memory that later sessions read, relative to HOME.
pub const CLAUDE_MEM: &str = ".claude-mem";
const MAX_RECORD: u64 = 16 * 1024;
const MAX_SHOW: usize = 1024 * 1024;

/// What the host stores about a job when it starts.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Record {
    /// The id, which is also the name of the job's directory.
    pub id: String,
    /// The name the session gave the job; a later job may have the same one.
    pub name: String,
    /// The real path of the repository.
    pub root: String,
    /// The device number of the repository's directory.
    pub dev: u64,
    /// The inode number of the repository's directory.
    pub ino: u64,
    /// Whether the repository had a `.git` when the user was asked.
    pub git: bool,
    /// The directory the command runs in.
    pub cwd: String,
    /// The command as the user approved it.
    pub cmd: String,
    /// The session's unchecked reason.
    pub reason: String,
    /// Whether the job has the GPU.
    pub gpu: bool,
    /// The start in Unix seconds.
    pub started: u64,
}

impl Record {
    /// Reads the record in the job directory `dir`. Its id is the directory's name, its name is a
    /// task name, and its other texts are printable ASCII, so they can be shown as they are.
    ///
    /// # Errors
    ///
    /// Fails when `dir` is not a directory, or the record is not a private file of this user, is
    /// too large, or does not hold such values.
    pub fn read(dir: &Path) -> io::Result<Self> {
        if !fs::symlink_metadata(dir)?.is_dir() {
            return Err(io::Error::other("not a job directory"));
        }

        let text = read_private(&dir.join(RECORD), MAX_RECORD)?;
        let record: Self = serde_json::from_slice(&text)?;
        let texts = [&record.root, &record.cwd, &record.cmd, &record.reason];

        if !is_id(record.id.as_bytes())
            || dir.file_name() != Some(record.id.as_ref())
            || !task::is_name(record.name.as_bytes())
            || !texts.iter().all(|text| printable(text.as_bytes()))
        {
            return Err(io::Error::other("invalid record"));
        }

        Ok(record)
    }

    /// How long the job has run, in one unit such as `59m` or `2d`; for a job that no longer runs, up
    /// to its end, or to its last output when `status` does not have the end.
    pub fn run_time(&self, home: &Path, status: Status) -> String {
        let end = if status.state.runs() {
            Some(SystemTime::now())
        } else {
            status.ended.or_else(|| {
                fs::symlink_metadata(dir(home, &self.id).join(LOG))
                    .and_then(|meta| meta.modified())
                    .ok()
            })
        };
        let end = end
            .and_then(|end| end.duration_since(UNIX_EPOCH).ok())
            .map_or(self.started, |end| end.as_secs());

        short_time(end.saturating_sub(self.started))
    }
}

/// Reads the record `path` of a job or a session.
///
/// # Errors
///
/// Fails when `path` is not a private file of this user or is larger than `limit` bytes.
pub fn read_private(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = open_regular(path)?;
    let meta = file.metadata()?;

    if meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("not a private file of this user"));
    }

    let mut text = Vec::new();

    file.take(limit + 1).read_to_end(&mut text)?;

    if text.len() as u64 > limit {
        return Err(io::Error::other("record too large"));
    }

    Ok(text)
}

/// Whether `id` is a job id: `<Unix seconds>-<pid of the broker>`. Only a checked id may become
/// part of a path or a unit name.
pub fn is_id(id: &[u8]) -> bool {
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);

    id.iter()
        .position(|&b| b == b'-')
        .is_some_and(|dash| digits(&id[..dash]) && digits(&id[dash + 1..]))
}

/// Whether a job gets the `extraBindPaths` entry `entry`, a path relative to HOME: not when it is,
/// contains or lies below `~/.claude-mem`, which a job could use to write into later sessions.
pub fn gets_extra(entry: &str) -> bool {
    let (entry, memory) = (Path::new(entry), Path::new(CLAUDE_MEM));

    !entry.starts_with(memory) && !memory.starts_with(entry)
}

/// The directory of the job `id`.
pub fn dir(home: &Path, id: &str) -> PathBuf {
    home.join(ROOT).join(id)
}

/// The systemd user unit of the job `id`.
pub fn unit(id: &str) -> String {
    format!("{UNIT_PREFIX}{id}.service")
}

/// The id of the job that the systemd unit `unit` runs, or `None` when it is no job's unit.
pub fn unit_id(unit: &str) -> Option<&str> {
    unit.strip_prefix(UNIT_PREFIX)?
        .strip_suffix(".service")
        .filter(|id| is_id(id.as_bytes()))
}

/// The records of all jobs, newest first. Whatever [`Record::read`] refuses is left out.
///
/// # Errors
///
/// Fails when [`ROOT`] exists and cannot be read.
pub fn records(home: &Path) -> io::Result<Vec<Record>> {
    let entries = match fs::read_dir(home.join(ROOT)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut records = Vec::new();

    for entry in entries {
        records.extend(Record::read(&entry?.path()));
    }

    records.sort_by(|a, b| (b.started, &b.id).cmp(&(a.started, &a.id)));

    Ok(records)
}

/// What systemd says about a job's command. `Display` gives the words a list shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// The command runs.
    Running,
    /// The command was told to stop and has not ended yet.
    Stopping,
    /// The command ended with this exit code.
    Exited(i32),
    /// This signal ended the command.
    Signaled(i32),
    /// The command no longer runs, and systemd does not know how it ended.
    Unknown,
}

impl State {
    /// Whether the command has not ended yet.
    pub fn runs(self) -> bool {
        matches!(self, Self::Running | Self::Stopping)
    }
}

impl Display for State {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match *self {
            Self::Running => f.write_str("running"),
            Self::Stopping => f.write_str("stopping"),
            Self::Exited(code) => write!(f, "exited {code}"),
            Self::Signaled(signal) => match signal_name(signal) {
                Some(name) => write!(f, "killed by {name}"),
                None => write!(f, "killed by signal {signal}"),
            },
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

/// A job's state, and the end of its command when systemd knows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    /// The state of the command.
    pub state: State,
    /// When the command ended.
    pub ended: Option<SystemTime>,
}

/// What systemd says about the jobs `ids`, in their order, asked within `limit` from `systemctl`:
/// the program, with the environment it is to have apart from `LD_*` variables, which it never gets.
///
/// # Errors
///
/// Fails when `systemctl` fails, does not answer in time or leaves a job out, so a failed query
/// is never taken for jobs that ended.
pub fn states(mut systemctl: Command, ids: &[&str], limit: Duration) -> io::Result<Vec<Status>> {
    // Without a unit `systemctl show` describes the manager itself.
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    // The caller's directory can be the repository, where a relative path leads to a jail's files.
    without_ld(&mut systemctl)
        .current_dir("/")
        .args(["--user", "show", "--timestamp=unix"])
        .args(ids.iter().map(|id| unit(id)))
        .args(["-p", "Id", "-p", "ActiveState", "-p", "SubState"])
        .args(["-p", "ExecMainCode", "-p", "ExecMainStatus"])
        .args(["-p", "ExecMainExitTimestamp"])
        .stderr(Stdio::null());

    let (status, out) = wait(&mut systemctl, Instant::now() + limit, MAX_SHOW)
        .ok_or_else(|| io::Error::other("systemctl could not run or did not answer in time"))?;

    if !status.success() {
        return Err(io::Error::other(format!("systemctl failed with {status}")));
    }

    parse_states(&String::from_utf8_lossy(&out), ids)
}

fn parse_states(out: &str, ids: &[&str]) -> io::Result<Vec<Status>> {
    let mut states = HashMap::new();

    for block in out.split("\n\n") {
        let fields: HashMap<&str, &str> = block
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();

        if let Some(id) = fields.get("Id").copied().and_then(unit_id) {
            states.insert(id, parse_status(&fields)?);
        }
    }

    ids.iter()
        .map(|id| {
            let status = states.get(id).copied();

            status.ok_or_else(|| unparsable(&unit(id)))
        })
        .collect()
}

fn unparsable(what: &str) -> io::Error {
    io::Error::other(format!("systemctl gave no valid answer for {what}"))
}

fn parse_status(fields: &HashMap<&str, &str>) -> io::Result<Status> {
    let field = |name| fields.get(name).copied().ok_or_else(|| unparsable(name));
    let number = |name| field(name)?.parse().map_err(|_| unparsable(name));
    let state = match (field("ActiveState")?, field("SubState")?) {
        ("deactivating", _) => State::Stopping,
        ("active", "exited") | ("failed" | "inactive", _) => {
            let status = number("ExecMainStatus")?;

            match number("ExecMainCode")? {
                libc::CLD_EXITED => State::Exited(status),
                libc::CLD_KILLED | libc::CLD_DUMPED => State::Signaled(status),
                _ => State::Unknown,
            }
        }
        _ => State::Running,
    };
    // Not worth an error, since the callers can do without it.
    let ended = fields
        .get("ExecMainExitTimestamp")
        .and_then(|time| time.strip_prefix('@')?.parse().ok())
        .and_then(|secs| UNIX_EPOCH.checked_add(Duration::from_secs(secs)));

    Ok(Status { state, ended })
}

/// The last `count` lines of `log`, at least one; a line break at its end begins no further line.
pub fn last_lines(log: &[u8], count: usize) -> &[u8] {
    let body = log.strip_suffix(b"\n").unwrap_or(log);
    let start = (0..body.len())
        .rev()
        .filter(|&i| body[i] == b'\n')
        .nth(count.saturating_sub(1))
        .map_or(0, |i| i + 1);

    &log[start..]
}

/// The text of a log that is safe to show on a terminal: of a line that was rewritten with `\r`
/// only the last version, and every byte outside printable ASCII and tab as `?`. A line that
/// `log` holds only in part is treated as a whole one.
pub fn clean(log: &[u8]) -> String {
    log.split(|&b| b == b'\n')
        .map(|line| {
            let end = line.iter().rposition(|&b| b != b'\r').map_or(0, |i| i + 1);
            let start = line[..end]
                .iter()
                .rposition(|&b| b == b'\r')
                .map_or(0, |i| i + 1);

            line[start..end]
                .iter()
                .map(|&b| match b {
                    b'\t' | b' '..=b'~' => char::from(b),
                    _ => '?',
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `secs` seconds in the largest unit that fits, rounded down: `59s`, `59m`, `23h` or `2d`.
pub fn short_time(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{File, Permissions};
    use std::os::unix::fs::{PermissionsExt, symlink};

    use test_support::{bash, install_executable, unique};

    use super::*;

    fn home() -> PathBuf {
        // Beside the test binary, since /tmp may be mounted noexec.
        let home = std::env::current_exe()
            .unwrap()
            .with_file_name(unique("host-service-job"));

        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join(ROOT)).unwrap();
        home
    }

    fn record(id: &str, started: u64) -> Record {
        Record {
            id: id.into(),
            name: "train".into(),
            root: "/c/app".into(),
            dev: 1,
            ino: 2,
            git: true,
            cwd: "/c/app/src".into(),
            cmd: "python train.py \"$X\"".into(),
            reason: "train the model overnight".into(),
            gpu: true,
            started,
        }
    }

    fn write(home: &Path, id: &str, text: &[u8]) -> PathBuf {
        let dir = dir(home, id);
        let path = dir.join(RECORD);

        fs::create_dir(&dir).unwrap();
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        dir
    }

    fn json(record: &Record) -> Vec<u8> {
        serde_json::to_vec(record).unwrap()
    }

    #[test]
    fn ids_and_units_follow_their_pattern() {
        assert!(is_id(b"1766620800-4242") && is_id(b"0-1"));
        for id in [
            "", "-", "1", "1-", "-1", "1-2-3", "1--2", "1-2a", "+1-2", "1-2\n", "../1-2", "*",
        ] {
            assert!(!is_id(id.as_bytes()), "{id}");
        }

        assert_eq!(unit_id(&unit("17-4")), Some("17-4"));
        for unit in [
            "claude-jail-17.service",
            "claude-job-17.service",
            "claude-job-17-4.scope",
        ] {
            assert_eq!(unit_id(unit), None, "{unit}");
        }
    }

    #[test]
    fn a_job_gets_no_entry_that_overlaps_the_memory_of_the_sessions() {
        for entry in [".claude-mem", ".claude-mem/", ".claude-mem/logs", ""] {
            assert!(!gets_extra(entry), "{entry:?}");
        }

        for entry in ["data", ".claude-memory", ".claude", "data/.claude-mem"] {
            assert!(gets_extra(entry), "{entry:?}");
        }
    }

    #[test]
    fn records_lists_the_newest_first_and_leaves_out_what_it_cannot_trust() {
        let home = home();
        let changed = |id: &str, change: fn(&mut Record)| {
            let mut record = record(id, 1);

            change(&mut record);
            write(&home, id, &json(&record));
        };

        for (id, started) in [("9-1", 9), ("100-1", 100), ("20-1", 20)] {
            write(&home, id, &json(&record(id, started)));
        }

        changed("1-1", |record| record.id = "1-2".into());
        changed("1-3", |record| record.name = "../x".into());
        changed("1-4", |record| record.cmd = "a\u{1b}[2J".into());
        changed("1-5", |record| record.root = "/c/\u{e9}".into());
        changed("1-6", |record| record.reason = "a\nb".into());
        changed("1-7", |record| record.cwd = "/c\r".into());
        write(&home, "job", &json(&record("job", 1)));
        write(&home, "2-1", b"{\"id\":");

        let mut large = json(&record("2-2", 1));

        large.resize(large.len() + MAX_RECORD as usize, b' ');
        write(&home, "2-2", &large);

        let open = write(&home, "2-3", &json(&record("2-3", 1)));

        fs::set_permissions(open.join(RECORD), Permissions::from_mode(0o644)).unwrap();
        fs::create_dir(dir(&home, "2-4")).unwrap();
        fs::write(dir(&home, "2-5"), "").unwrap();

        // Both links would lead to a record that is valid under the link's name.
        let outside = home.join("2-6");

        fs::create_dir(&outside).unwrap();
        fs::rename(
            write(&home, "2-6", &json(&record("2-6", 1))).join(RECORD),
            outside.join(RECORD),
        )
        .unwrap();
        symlink(outside.join(RECORD), dir(&home, "2-6").join(RECORD)).unwrap();

        let linked = Record::read(&dir(&home, "2-6")).is_err();

        fs::remove_dir_all(dir(&home, "2-6")).unwrap();
        symlink(&outside, dir(&home, "2-6")).unwrap();

        let records = records(&home).unwrap();

        fs::remove_dir_all(&home).unwrap();
        assert!(linked);
        assert_eq!(
            records,
            [record("100-1", 100), record("20-1", 20), record("9-1", 9)]
        );
    }

    #[test]
    fn records_of_a_home_without_jobs_are_empty() {
        let home = home();

        fs::remove_dir(home.join(ROOT)).unwrap();

        let none = records(&home).unwrap();

        fs::write(home.join(ROOT), "").unwrap();

        let unreadable = records(&home).is_err();

        fs::remove_dir_all(&home).unwrap();
        assert!(none.is_empty() && unreadable);
    }

    #[test]
    fn a_job_runs_until_now_its_end_or_its_last_output() {
        let home = home();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let record = record("5-1", now.as_secs() - 7300);
        let status = |state, ended| Status { state, ended };
        let without_log = record.run_time(&home, status(State::Unknown, None));
        let end = Some(UNIX_EPOCH + Duration::from_secs(record.started + 3600));

        fs::create_dir(dir(&home, "5-1")).unwrap();
        File::create(dir(&home, "5-1").join(LOG))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(record.started + 125))
            .unwrap();

        let times = [
            (State::Running, None),
            (State::Stopping, end),
            (State::Exited(0), end),
            (State::Exited(0), None),
        ]
        .map(|(state, ended)| record.run_time(&home, status(state, ended)));

        fs::remove_dir_all(&home).unwrap();
        assert_eq!(without_log, "0s");
        assert_eq!(times, ["2h", "2h", "1h", "2m"]);
    }

    #[test]
    fn short_time_rounds_down_to_one_unit() {
        for (secs, text) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (3599, "59m"),
            (3600, "1h"),
            (86399, "23h"),
            (86400, "1d"),
            (200_000, "2d"),
        ] {
            assert_eq!(short_time(secs), text);
        }
    }

    fn block(id: &str, active: &str, sub: &str, code: i32, status: i32) -> String {
        format!(
            "ExecMainCode={code}\nExecMainStatus={status}\nId=claude-job-{id}.service\n\
             ActiveState={active}\nSubState={sub}\nExecMainExitTimestamp=\n"
        )
    }

    #[test]
    fn a_state_follows_the_unit_and_its_command() {
        for (active, sub, code, status, state, text) in [
            ("active", "running", 0, 0, State::Running, "running"),
            ("activating", "start", 0, 0, State::Running, "running"),
            (
                "deactivating",
                "stop-sigterm",
                0,
                0,
                State::Stopping,
                "stopping",
            ),
            (
                "deactivating",
                "final-sigterm",
                1,
                143,
                State::Stopping,
                "stopping",
            ),
            ("active", "exited", 1, 0, State::Exited(0), "exited 0"),
            ("failed", "failed", 1, 143, State::Exited(143), "exited 143"),
            (
                "failed",
                "failed",
                2,
                9,
                State::Signaled(9),
                "killed by SIGKILL",
            ),
            (
                "failed",
                "failed",
                3,
                11,
                State::Signaled(11),
                "killed by SIGSEGV",
            ),
            (
                "failed",
                "failed",
                2,
                40,
                State::Signaled(40),
                "killed by signal 40",
            ),
            ("failed", "failed", 0, 0, State::Unknown, "unknown"),
            ("inactive", "dead", 0, 0, State::Unknown, "unknown"),
        ] {
            let parsed = parse_states(&block("1-1", active, sub, code, status), &["1-1"]);

            assert_eq!(
                parsed.unwrap(),
                [Status { state, ended: None }],
                "{active}/{sub}"
            );
            assert_eq!(state.to_string(), text);
            assert_eq!(state.runs(), matches!(text, "running" | "stopping"));
        }
    }

    #[test]
    fn an_answer_that_is_incomplete_or_malformed_is_an_error() {
        let out = block("1-1", "active", "exited", 1, 0);
        let without = |line: &str| out.replace(line, "");

        for (out, ids, what) in [
            (out.clone(), &["1-1", "1-2"][..], "claude-job-1-2.service"),
            (String::new(), &["1-1"], "claude-job-1-1.service"),
            (without("SubState=exited\n"), &["1-1"], "SubState"),
            (without("ExecMainCode=1\n"), &["1-1"], "ExecMainCode"),
            (
                out.replace("Status=0", "Status=x"),
                &["1-1"],
                "ExecMainStatus",
            ),
        ] {
            assert_eq!(
                parse_states(&out, ids).unwrap_err().to_string(),
                format!("systemctl gave no valid answer for {what}")
            );
        }
    }

    #[test]
    fn an_end_that_cannot_be_read_is_unknown() {
        let out = block("1-1", "active", "exited", 1, 0);
        let line = "ExecMainExitTimestamp=";
        let too_late = format!("{line}@{}", u64::MAX);

        for (end, ended) in [
            ("ExecMainExitTimestamp=@125", Some(125)),
            (line, None),
            ("", None),
            ("ExecMainExitTimestamp=n/a", None),
            ("ExecMainExitTimestamp=125", None),
            ("ExecMainExitTimestamp=@x", None),
            (&too_late, None),
        ] {
            assert_eq!(
                parse_states(&out.replace(line, end), &["1-1"]).unwrap(),
                [Status {
                    state: State::Exited(0),
                    ended: ended.map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
                }],
                "{end}"
            );
        }
    }

    #[test]
    fn states_asks_once_and_keeps_the_order_of_the_ids() {
        let home = home();
        let systemctl = home.join("systemctl");

        fs::write(
            home.join("out"),
            [
                block("1-1", "active", "running", 0, 0),
                block("2-1", "active", "exited", 1, 3),
            ]
            .join("\n"),
        )
        .unwrap();
        install_executable(
            &systemctl,
            &format!(
                "#!{}\nfrom=$PWD\ncd {}\necho \"$from $*\" >>argv\ncat out\n\
                 echo \"${{LD_LIBRARY_PATH-unset}} ${{LD_NONE-unset}} $KEPT\" >env\n\
                 if [[ -e hang ]]; then exec sleep 30; fi\n[[ ! -e fail ]]\n",
                bash().display(),
                home.display()
            ),
        );

        let ask = |ids: &[&str], limit| {
            let mut command = Command::new(&systemctl);

            command
                .env("LD_LIBRARY_PATH", "/none")
                .env("LD_NONE", "1")
                .env("KEPT", "kept");
            states(command, ids, limit)
        };
        let none = ask(&[], STATES_TIMEOUT).unwrap();
        let both = ask(&["2-1", "1-1"], STATES_TIMEOUT).unwrap();
        let argv = fs::read_to_string(home.join("argv")).unwrap();
        let env = fs::read_to_string(home.join("env")).unwrap();

        fs::write(home.join("fail"), "").unwrap();

        let failed = ask(&["1-1"], STATES_TIMEOUT).unwrap_err().to_string();

        fs::write(home.join("hang"), "").unwrap();

        let hangs = ask(&["1-1"], Duration::from_millis(300))
            .unwrap_err()
            .to_string();

        fs::remove_dir_all(&home).unwrap();
        assert!(none.is_empty());
        assert_eq!(env, "unset unset kept\n");
        assert_eq!(failed, "systemctl failed with exit status: 1");
        assert_eq!(hangs, "systemctl could not run or did not answer in time");
        assert_eq!(
            [both[0].state, both[1].state],
            [State::Exited(3), State::Running]
        );
        assert_eq!(
            argv,
            "/ --user show --timestamp=unix claude-job-2-1.service claude-job-1-1.service -p Id \
             -p ActiveState -p SubState -p ExecMainCode -p ExecMainStatus -p \
             ExecMainExitTimestamp\n"
        );
    }

    #[test]
    fn a_log_ends_with_its_last_lines() {
        for (log, shown) in [
            ("", ""),
            ("a", "a"),
            ("a\nb\n", "a\nb\n"),
            ("a\nb\nc\n", "b\nc\n"),
            ("a\nb\nc", "b\nc"),
            ("a\n\n\n", "\n\n"),
        ] {
            assert_eq!(last_lines(log.as_bytes(), 2), shown.as_bytes(), "{log:?}");
        }
    }

    #[test]
    fn clean_keeps_the_last_version_of_a_line_and_only_safe_characters() {
        for (log, text) in [
            (&b""[..], ""),
            (b"a\nb\n", "a\nb\n"),
            (b"a\r\nb\r\n", "a\nb\n"),
            (b"10%\r20%\r30%\n", "30%\n"),
            (b"x\n10%\r20%\r", "x\n20%"),
            (b"a\rb\r\r\n\r\n\r", "b\n\n"),
            (b"\ta b~\n", "\ta b~\n"),
            (b"\x1b[2J\x07\x7f\0\n", "?[2J???\n"),
            ("\u{e9}\u{9b}".as_bytes(), "????"),
            (b"\xff\x0b", "??"),
        ] {
            assert_eq!(clean(log), text, "{log:?}");
        }
    }
}
