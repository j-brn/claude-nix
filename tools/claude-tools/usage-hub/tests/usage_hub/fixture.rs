use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::SystemTime;

use jiff::ToSpan;
use test_support::{Client, Reply, Served, Stderr, start_listening, tmpfs_dir, unique};
use usage_format::{Index, Sha256Hex, utc_date};

pub const PROGRAM: &str = "claude-usage-hub";
pub const EMPTY_DAY: &str = r#"{"rows":[]}"#;

/// The token of `machine`.
pub fn token(machine: &str) -> String {
    format!("token-of-{machine}")
}

/// The argument value that lets `machine` in.
pub fn token_hash(machine: &str) -> String {
    format!("{machine}={}", Sha256Hex::of(token(machine).as_bytes()))
}

/// The service's command with its listeners on free ports.
pub fn command(state: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_claude-usage-hub"));

    command
        .args(["--listen", "127.0.0.1:0", "--metrics-listen", "127.0.0.1:0"])
        .arg("--state-dir")
        .arg(state)
        .stdin(Stdio::null());

    command
}

/// The current UTC day moved by `days`.
pub fn day(days: i64) -> String {
    let today = utc_date(SystemTime::now().into());

    today.checked_add(days.days()).unwrap().to_string()
}

/// A day with one row, whose input tokens are `input`.
pub fn day_with(input: u64) -> String {
    format!(
        r#"{{"rows":[{{"account":"a","model":"m","project":"p","in":{input},"out":0,"cr":0,"cw":0,"un":0,"calls":1,"usd_micro":null}}]}}"#
    )
}

/// A running service.
pub struct Hub {
    served: Served,
    port: u16,
    pub metrics_port: u16,
    pub stderr: Stderr,
    pub state: PathBuf,
}

impl Hub {
    /// Starts the service on an empty state directory for `machines`.
    pub fn start(machines: &[&str]) -> Self {
        let state = tmpfs_dir(Path::new(&unique("usage-hub")));
        let (child, port, metrics_port, stderr) = spawn(&state, machines);

        Self {
            served: Served::new(child, [state.clone(), state.clone()]),
            port,
            metrics_port,
            stderr,
            state,
        }
    }

    /// Kills the service, calls `between` and starts it on the same state for `machines`.
    pub fn restart(&mut self, machines: &[&str], between: impl FnOnce(&Path)) {
        self.served.child.kill().unwrap();
        self.served.child.wait().unwrap();
        between(&self.state);
        (self.served.child, self.port, self.metrics_port, self.stderr) =
            spawn(&self.state, machines);
    }

    /// A client with the token of `machine`.
    pub fn client(&self, machine: &str) -> Client {
        self.client_with(vec![(
            "Authorization",
            format!("Bearer {}", token(machine)),
        )])
    }

    /// A client whose requests have `headers`.
    pub fn client_with(&self, mut headers: Vec<(&'static str, String)>) -> Client {
        headers.push(("Host", "usage.example".to_owned()));

        Client {
            port: self.port,
            headers,
            content_type: Some("application/json"),
        }
    }

    /// Stores `body` at `path` below `/v1/usage/` as `machine`.
    pub fn put(&self, machine: &str, path: &str, body: &str) -> Reply {
        self.client(machine)
            .request("PUT", &format!("/v1/usage/{path}"), &[], body)
    }

    /// Reads `path` below `/v1/usage/` as `machine`.
    pub fn get(&self, machine: &str, path: &str) -> Reply {
        self.client(machine)
            .request("GET", &format!("/v1/usage/{path}"), &[], "")
    }

    /// The index as `machine` gets it.
    pub fn index(&self, machine: &str) -> Index {
        let reply = self.get(machine, "index");

        assert_eq!(reply.status, 200);

        Index::parse(reply.body.as_bytes()).unwrap()
    }

    /// The text of the metrics.
    pub fn metrics(&self) -> Reply {
        Client {
            port: self.metrics_port,
            headers: vec![("Host", "usage.example".to_owned())],
            content_type: None,
        }
        .request("GET", "/metrics", &[], "")
    }

    /// The files stored in `dir` of the state directory, sorted.
    pub fn files(&self, dir: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .state
            .join(dir)
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();

        names.sort();

        names
    }
}

fn spawn(state: &Path, machines: &[&str]) -> (Child, u16, u16, Stderr) {
    let mut command = command(state);

    for machine in machines {
        command.args(["--token-hash", &token_hash(machine)]);
    }

    let (child, port, stderr) = start_listening(&mut command, PROGRAM, &[]);
    let text = stderr.text();
    let metrics_port = text
        .lines()
        .find_map(|line| line.strip_prefix("claude-usage-hub: metrics on "))
        .unwrap()
        .parse()
        .unwrap();

    (child, port, metrics_port, stderr)
}
