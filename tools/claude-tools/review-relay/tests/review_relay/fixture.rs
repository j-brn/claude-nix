use std::fs;
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;

use test_support::{
    Client, Reply, Served, Stderr, connect, read_head, start_listening, tmpfs_dir, unique,
};
use usage_format::Sha256Hex;

use crate::container::Container;
use crate::front::Front;

pub const PROGRAM: &str = "claude-review-relay";
pub const ID: &str = "0123456789abcdef";
pub const LABEL: &str = "0123456789abcdef0123456789abcdef";
pub const PUBLIC_HOST: &str = "review.example";
pub const FRAME_HOST: &str = "review-frame.example";
/// What a host answers once it is connected to the container.
pub const ACK: u8 = 2;
pub const BEARER: (&str, &str) = ("Authorization", "Bearer claude-jail");

pub fn command(subcommand: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_claude-review-relay"));

    command.arg(subcommand).stdin(Stdio::null());

    command
}

/// The token of `machine`.
pub fn token(machine: &str) -> String {
    format!("token-of-{machine}")
}

/// The relay's command for the machines `one` and `two`, with its listeners on free ports.
pub fn serve() -> Command {
    let mut command = command("serve");

    for name in ["tunnel", "shell", "frame"] {
        command.args([&format!("--{name}-listen"), "127.0.0.1:0"]);
    }

    for machine in ["one", "two"] {
        let hash = Sha256Hex::of(token(machine).as_bytes());

        command.args(["--token-hash", &format!("{machine}={hash}")]);
    }

    command.args(["--public-host", PUBLIC_HOST, "--frame-host", FRAME_HOST]);

    command
}

fn port_of(stderr: &Stderr, listener: &str) -> u16 {
    stderr
        .text()
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{PROGRAM}: {listener} on ")))
        .unwrap()
        .parse()
        .unwrap()
}

fn client(port: u16) -> Client {
    Client {
        port,
        headers: vec![("Host", "browser.example".to_owned())],
        content_type: None,
    }
}

/// A running relay and the TLS end in front of it.
pub struct Relay {
    served: Served,
    pub stderr: Stderr,
    pub tunnel: u16,
    pub shell: Client,
    pub frame: Client,
    pub front: Front,
    pub certificate: PathBuf,
}

impl Relay {
    pub fn start() -> Self {
        let dir = tmpfs_dir(Path::new(&unique("review-relay")));
        let certificate = dir.join("certificate.pem");
        let (child, shell, stderr) = start_listening(&mut serve(), PROGRAM, &[]);
        let tunnel = port_of(&stderr, "tunnel");

        Self {
            served: Served::new(child, [dir.clone(), dir]),
            tunnel,
            shell: client(shell),
            frame: client(port_of(&stderr, "frame")),
            front: Front::start(tunnel, &certificate),
            stderr,
            certificate,
        }
    }

    pub fn stop(&mut self) {
        self.served.child.kill().unwrap();
        self.served.child.wait().unwrap();
    }

    /// Starts the relay again. Its ports are new, since another test may have taken the old ones.
    pub fn start_again(&mut self) {
        (self.served.child, self.shell.port, self.stderr) =
            start_listening(&mut serve(), PROGRAM, &[]);
        assert_ne!(self.shell.port, 0, "{}", self.stderr.text());

        self.frame.port = port_of(&self.stderr, "frame");
        self.tunnel = port_of(&self.stderr, "tunnel");
        self.front.relay.store(self.tunnel, Ordering::SeqCst);
    }

    /// Dials the tunnel listener for the review `id` as `machine`, and returns the answer's status
    /// and the connection.
    pub fn dial(&self, machine: &str, id: &str, frame: Option<&str>) -> (u16, TcpStream) {
        let authorization = format!("Bearer {}", token(machine));
        let mut headers = vec![
            ("Host", PUBLIC_HOST),
            ("Authorization", authorization.as_str()),
            ("Connection", "upgrade"),
            ("Upgrade", "review-tunnel"),
        ];

        headers.extend(frame.map(|label| ("Review-Frame", label)));

        dial(self.tunnel, &format!("/_tunnel/{id}"), &headers)
    }
}

/// Sends a request for `path` and returns the answer's status and the connection.
pub fn dial(port: u16, path: &str, headers: &[(&str, &str)]) -> (u16, TcpStream) {
    let mut conn = connect(port);
    let head = client(port).raw_request("GET", path, headers, "");

    conn.write_all(head.as_bytes()).unwrap();

    let (status, _) = read_head(&mut BufReader::new(&conn)).unwrap();

    (status.split(' ').nth(1).unwrap().parse().unwrap(), conn)
}

/// The running service of the machine `one`.
pub struct Host {
    served: Served,
    pub stderr: Stderr,
    pub port: u16,
    pub state_file: PathBuf,
    relay: String,
    certificate: PathBuf,
    ports: String,
}

impl Host {
    pub fn start(relay: &Relay) -> Self {
        Self::start_with(relay, "1024-65535", |_| ())
    }

    /// Starts the service for reviews on `ports`, after `prepare` got the path of its state file.
    pub fn start_with(relay: &Relay, ports: &str, prepare: impl FnOnce(&Path)) -> Self {
        let dir = tmpfs_dir(Path::new(&unique("review-host")));
        let state_file = dir.join("reviews.json");
        let url = format!("https://localhost:{}", relay.front.port);

        // A token file usually ends with a line break.
        fs::write(dir.join("token"), format!("{}\n", token("one"))).unwrap();
        prepare(&state_file);

        let (child, port, stderr) = spawn(&url, &relay.certificate, ports, &state_file);

        assert_ne!(port, 0, "{}", stderr.text());

        Self {
            served: Served::new(child, [dir.clone(), dir]),
            stderr,
            port,
            state_file,
            relay: url,
            certificate: relay.certificate.clone(),
            ports: ports.to_owned(),
        }
    }

    /// Kills the service, calls `between` with the path of its state file and starts it again.
    pub fn restart(&mut self, between: impl FnOnce(&Path)) {
        self.served.child.kill().unwrap();
        self.served.child.wait().unwrap();
        between(&self.state_file);
        (self.served.child, self.port, self.stderr) = spawn(
            &self.relay,
            &self.certificate,
            &self.ports,
            &self.state_file,
        );
        assert_ne!(self.port, 0, "{}", self.stderr.text());
    }

    /// Sends a request to the control API as a jail does, with `headers` in place of its own.
    pub fn control(&self, method: &str, id: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let client = Client {
            port: self.port,
            headers: vec![
                ("Host", format!("127.0.0.1:{}", self.port)),
                (BEARER.0, BEARER.1.to_owned()),
            ],
            content_type: Some("application/json"),
        };

        client.request(method, &format!("/v1/reviews/{id}"), headers, body)
    }

    /// Registers the review `id` on `port` and returns the status.
    pub fn put(&self, id: &str, port: u16, frame: Option<&str>) -> u16 {
        let frame = frame.map_or("null".to_owned(), |label| format!("\"{label}\""));
        let body = format!(r#"{{"port":{port},"frame":{frame}}}"#);

        self.control("PUT", id, &[], &body).status
    }

    pub fn delete(&self, id: &str) -> u16 {
        self.control("DELETE", id, &[], "").status
    }

    /// The text of the state file.
    pub fn state(&self) -> String {
        fs::read_to_string(&self.state_file).unwrap_or_default()
    }
}

fn spawn(relay: &str, certificate: &Path, ports: &str, state_file: &Path) -> (Child, u16, Stderr) {
    let mut command = command("connect");

    command
        .args([
            "--listen",
            "127.0.0.1:0",
            "--relay",
            relay,
            "--ports",
            ports,
        ])
        .arg("--token-file")
        .arg(state_file.with_file_name("token"))
        .arg("--state-file")
        .arg(state_file)
        .env("SSL_CERT_FILE", certificate)
        .env_remove("SSL_CERT_DIR");

    start_listening(&mut command, PROGRAM, &[])
}

/// A design review that the relay publishes.
pub struct Published {
    pub host: Host,
    pub relay: Relay,
    pub container: Container,
}

impl Published {
    pub fn new(container: Container) -> Self {
        let relay = Relay::start();
        let host = Host::start(&relay);

        assert_eq!(host.put(ID, container.port, Some(LABEL)), 200);

        Self {
            host,
            relay,
            container,
        }
    }

    /// Requests `path` below the review's own on the shell listener.
    pub fn shell(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let path = format!("/{ID}{path}");

        self.relay.shell.request(method, &path, headers, body)
    }

    /// Requests `path` below the review's own on the frame listener.
    pub fn frame(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> Reply {
        let path = format!("/{LABEL}{path}");

        self.relay.frame.request(method, &path, headers, "")
    }
}
