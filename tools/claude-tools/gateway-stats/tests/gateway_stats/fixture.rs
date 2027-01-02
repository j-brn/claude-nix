use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use std::{fs, thread};

use jiff::ToSpan;
use serde_json::{Value, json};
use test_support::{Served, read_head, start_listening, tmpfs_dir, unique};
use usage_format::{DayFile, DayName, Sha256Hex, utc_date};

const PROGRAM: &str = env!("CARGO_BIN_EXE_claude-gateway-stats");
pub const SESSION: &str = "00000000-0000-4000-8000-000000000001";

/// The UTC day `days` from today.
pub fn day(days: i64) -> DayName {
    let today = utc_date(SystemTime::now().into());

    DayName::try_from(today.checked_add(days.days()).unwrap()).unwrap()
}

/// The token of `machine`.
pub fn token(machine: &str) -> String {
    format!("invented-token-of-{machine}")
}

/// A line of the gateway for a call of claude-opus-5-6 by the account `one`.
pub fn record() -> Value {
    json!({
        "t": 1, "auth": "one.json", "provider": "claude", "model": "claude-opus-5-6",
        "in": 1, "out": 2, "cr": 3, "cw": 4, "un": 5, "sid": format!("claude:{SESSION}"), "ok": true,
    })
}

/// [`record`] with `changes`.
pub fn record_with(changes: Value) -> Value {
    let mut record = record();

    for (key, value) in changes.as_object().unwrap() {
        record[key] = value.clone();
    }

    record
}

/// A host with the program's directories.
pub struct Host {
    root: PathBuf,
    has_tasks: bool,
}

impl Host {
    /// A host with prices, one account and no records.
    pub fn new() -> Self {
        let host = Self {
            root: tmpfs_dir(Path::new(&unique("gateway-stats"))),
            has_tasks: false,
        };

        host.write(
            "prices.json",
            r#"{"claude-opus-5-6":{"rates":{"in":4000000,"out":20000000,"cr":200000,"cw":8000000}}}"#,
        );
        host.accounts(&json!([
            {"stem": "one", "type": "claude", "email": "one@example.com", "organization": "Org"},
        ]));
        fs::create_dir(host.root.join("projects")).unwrap();

        host
    }

    /// Like [`Host::new`], with ticks that are told where the meta tasks are.
    pub fn with_tasks() -> Self {
        let mut host = Self::new();

        host.has_tasks = true;

        host
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.path(path)).unwrap()
    }

    pub fn accounts(&self, accounts: &Value) {
        self.write("usage/accounts.json", accounts.to_string());
    }

    /// Creates the transcript of `session` in `project`.
    pub fn transcript(&self, project: &str, session: &str) {
        self.write(&format!("projects/{project}/{session}.jsonl"), "");
    }

    /// Creates the file that assigns `session` to `task`.
    pub fn task_session(&self, task: &str, session: &str) {
        self.write(&format!("task-sessions/{task}/{session}"), "");
    }

    /// Names a task by the symlink `name` to `target`.
    pub fn link_task(&self, name: &str, target: &str) {
        fs::create_dir_all(self.path("tasks")).unwrap();
        symlink(target, self.path("tasks").join(name)).unwrap();
    }

    /// Appends `lines` to the records of `day`.
    pub fn append(&self, day: DayName, lines: &str) {
        let path = self.raw(day);

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::options()
            .create(true)
            .append(true)
            .open(path)
            .unwrap()
            .write_all(lines.as_bytes())
            .unwrap();
    }

    /// Appends `records` to the records of `day`.
    pub fn record(&self, day: DayName, records: &[Value]) {
        let lines: String = records.iter().map(|record| format!("{record}\n")).collect();

        self.append(day, &lines);
    }

    pub fn raw(&self, day: DayName) -> PathBuf {
        self.path(&format!("usage/raw/{day}.jsonl"))
    }

    pub fn local(&self, day: DayName) -> PathBuf {
        self.path(&format!("state/rollup/local/{day}.json"))
    }

    pub fn tasks(&self, day: DayName) -> PathBuf {
        self.path(&format!("state/rollup/tasks/{day}.json"))
    }

    pub fn peer(&self, machine: &str, day: DayName) -> PathBuf {
        self.path(&format!("state/rollup/peers/{machine}/{day}.json"))
    }

    /// The rollup of `day`.
    pub fn day(&self, day: DayName) -> DayFile {
        DayFile::parse(&fs::read(self.local(day)).unwrap()).unwrap()
    }

    pub fn sync_record(&self) -> Value {
        serde_json::from_str(&self.read("state/sync.json")).unwrap()
    }

    /// Runs a tick with the further arguments `more`, which must succeed, and returns its stderr.
    pub fn tick(&self, more: &[&str]) -> String {
        let output = self.run(&[&["tick"], more].concat(), true);
        let stderr = String::from_utf8(output.stderr).unwrap();

        assert!(output.status.success(), "{stderr}");
        assert!(output.stdout.is_empty());

        stderr
    }

    /// Runs a tick that syncs with the service on `port` as `machine`, and returns its stderr.
    pub fn sync(&self, port: u16, machine: &str) -> String {
        self.write("token", format!("{}\n", token(machine)));

        let file = self.path("token");
        let stderr = self.tick(&[
            "--url",
            &format!("http://127.0.0.1:{port}"),
            "--token-file",
            file.to_str().unwrap(),
        ]);

        assert!(!stderr.contains(&token(machine)));

        stderr
    }

    /// What `stats` prints with the arguments `args`.
    pub fn stats(&self, args: &[&str]) -> String {
        let output = self.run(&[&["stats"], args].concat(), false);

        assert!(output.status.success(), "{output:?}");

        let text = String::from_utf8(output.stdout).unwrap();

        assert!(text.bytes().all(|b| matches!(b, b'\n' | b' '..=b'~')));

        text
    }

    /// Runs the program with `args` and its directories.
    pub fn run(&self, args: &[&str], tick: bool) -> Output {
        let mut command = Command::new(PROGRAM);

        command
            .args(args)
            .arg("--usage")
            .arg(self.path("usage"))
            .arg("--state")
            .arg(self.path("state"))
            // A sync that took it from here would not reach the service.
            .env("http_proxy", "http://127.0.0.1:1")
            .env("all_proxy", "http://127.0.0.1:1")
            .stdin(Stdio::null());

        if tick {
            for name in ["projects", "prices", "report"] {
                let file = if name == "prices" {
                    "prices.json"
                } else {
                    name
                };

                command.arg(format!("--{name}")).arg(self.path(file));
            }
        }

        if tick && self.has_tasks {
            for name in ["task-sessions", "tasks"] {
                command.arg(format!("--{name}")).arg(self.path(name));
            }
        }

        command.output().unwrap()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The real service, with a token for each of its machines.
pub struct Hub {
    served: Option<Served>,
    state: PathBuf,
    pub port: u16,
}

impl Hub {
    /// Starts the service on an empty state directory for `machines`.
    pub fn start(machines: &[&str]) -> Self {
        let state = tmpfs_dir(Path::new(&unique("gateway-stats-hub")));
        // Cargo names only the crate's own programs; those of its siblings are beside them.
        let program = Path::new(PROGRAM).with_file_name("claude-usage-hub");

        assert!(program.is_file(), "run cargo test --workspace");

        let mut command = Command::new(program);

        command
            .args(["--listen", "127.0.0.1:0", "--metrics-listen", "127.0.0.1:0"])
            .arg("--state-dir")
            .arg(&state)
            .stdin(Stdio::null());

        for machine in machines {
            let hash = Sha256Hex::of(token(machine).as_bytes());

            command.args(["--token-hash", &format!("{machine}={hash}")]);
        }

        let (child, port, _) = start_listening(&mut command, "claude-usage-hub", &[]);

        Self {
            served: Some(Served::new(child, [state.clone(), state.clone()])),
            state,
            port,
        }
    }

    /// Ends the service, whose port then refuses connections.
    pub fn stop(&mut self) {
        self.served = None;
    }

    pub fn day(&self, machine: &str, day: DayName) -> PathBuf {
        self.state.join(format!("{machine}/{day}.json"))
    }

    pub fn tasks(&self, machine: &str, day: DayName) -> PathBuf {
        self.state.join(format!("_tasks/{machine}/{day}.json"))
    }

    pub fn task_names(&self, machine: &str) -> PathBuf {
        self.state.join(format!("_task-names/{machine}.json"))
    }

    pub fn limits(&self, machine: &str) -> PathBuf {
        self.state.join(format!("limits/{machine}.json"))
    }
}

/// A server on a free port that answers each request with the status and body that `answer` gives
/// for its first line. Returns the port and the first lines of the requests so far.
pub fn fake_service(
    answer: impl Fn(&str) -> (u16, Vec<u8>) + Send + 'static,
) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);

    thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            let mut reader = BufReader::new(conn.try_clone().unwrap());

            conn.set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();

            let (first, headers) = read_head(&mut reader).unwrap();
            let length = headers
                .get("content-length")
                .map_or(0, |n| n.parse().unwrap());

            std::io::copy(&mut reader.take(length), &mut std::io::sink()).unwrap();

            let request = first.trim_end_matches(" HTTP/1.1").to_owned();
            let (status, body) = answer(&request);
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nLocation: http://127.0.0.1:{port}/moved\r\nConnection: close\r\n\r\n",
                body.len()
            );

            seen.lock().unwrap().push(request);
            // The client may stop reading an answer that is too long.
            let _ = conn
                .write_all(head.as_bytes())
                .and_then(|()| conn.write_all(&body));
        }
    });

    (port, requests)
}
