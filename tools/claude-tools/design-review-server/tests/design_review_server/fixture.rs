use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::{env, fs};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};
use test_support::{Client, Reply, Stderr, short_socket_dir, start_listening, unique, wait_until};

const SERVER: &str = env!("CARGO_BIN_EXE_design-review-server");
pub(crate) const TOKEN: &str = "abababababababababababababababababababababababababababababababab";
pub(crate) const ID: &str = "0123456789abcdef";
pub(crate) const FRAME: &str = "fedcba9876543210fedcba9876543210";
pub(crate) const TASK: &str = "demo-task_1.0";
const WAIT_STARTED: &str = "design-review-server: waiting for a verdict\n";
pub(crate) const MOCKUP: &str = "<!doctype html><title>mockup</title><p>mockup</p>\n";
pub(crate) const SINGLE: &str = r#"{"title":"Restyle","stage":"final","spec":"spec.md","artifacts":[
{"file":"index.html","stage":"final","title":"The page","note":"n","viewport":"phone","theme":"dark"},
{"file":"shot.png","stage":"final","title":"Screenshot"}]}"#;
pub(crate) const VARIANTS: &str = r#"{"title":"Layouts","stage":"layout","extra":{"ignored":true},"artifacts":[
{"file":"a/index.html","stage":"layout","variant":"A","title":"Variant A"},
{"file":"b/index.html","stage":"layout","variant":"B","title":"Variant B"},
{"file":"old.png","stage":"palette","variant":"C","title":"Earlier palette"}]}"#;

/// A server started for one test, with its stderr collected on a background thread.
pub(crate) struct Server {
    pub(crate) child: Child,
    pub(crate) port: u16,
    pub(crate) data: PathBuf,
    stderr: Stderr,
}

impl Server {
    pub(crate) fn start() -> Self {
        Self::start_with(&[])
    }

    /// Starts the server with `env` on top of the defaults; an empty value removes the setting.
    pub(crate) fn start_with(env: &[(&str, &str)]) -> Self {
        let name = unique("drs");
        let data = short_socket_dir(Path::new(&name));
        let mut command = Command::new(SERVER);

        command
            .env("DR_TOKEN", TOKEN)
            .env("DR_ID", ID)
            .env("DR_FRAME", FRAME)
            .env("DR_TASK", TASK)
            .env("DR_DATA", &data)
            .env("DR_PORT", "0")
            .env_remove("DR_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::null());

        let (child, port, stderr) = start_listening(&mut command, "design-review-server", env);

        Self {
            child,
            port,
            data,
            stderr,
        }
    }

    pub(crate) fn stderr(&self) -> String {
        self.stderr.text()
    }

    pub(crate) fn shell_host(&self) -> String {
        format!("{ID}.localhost:{}", self.port)
    }

    pub(crate) fn frame_host(&self) -> String {
        format!("{FRAME}.localhost:{}", self.port)
    }

    pub(crate) fn frame_origin(&self) -> String {
        format!("http://{}", self.frame_host())
    }

    /// Sends a request with the shell's Host and cookie, unless `headers` replaces them;
    /// an empty value leaves the header out.
    pub(crate) fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Reply {
        let client = Client {
            port: self.port,
            headers: vec![
                ("Host", self.shell_host()),
                ("Cookie", format!("other=1; dr={TOKEN}")),
            ],
            content_type: Some("application/json"),
        };

        client.request(method, path, headers, body)
    }

    pub(crate) fn get(&self, path: &str, headers: &[(&str, &str)]) -> Reply {
        self.request("GET", path, headers, "")
    }

    /// A GET on the frame host without a cookie and with `dest` as `Sec-Fetch-Dest`, which
    /// an empty `dest` leaves out.
    pub(crate) fn frame_get(&self, path: &str, dest: &str) -> Reply {
        let host = self.frame_host();

        self.get(
            path,
            &[("Host", &host), ("Cookie", ""), ("Sec-Fetch-Dest", dest)],
        )
    }

    pub(crate) fn state(&self) -> Value {
        let reply = self.get("/__dr/state", &[]);

        assert_eq!(reply.status, 200, "{}", reply.body);
        assert_eq!(reply.header("content-type"), Some("application/json"));

        serde_json::from_str(&reply.body).unwrap()
    }

    pub(crate) fn verdict(&self, body: &Value) -> Reply {
        self.request("POST", "/__dr/verdict", &[], &body.to_string())
    }

    pub(crate) fn incoming(&self) -> PathBuf {
        self.data.join("incoming")
    }

    /// Writes `files` into `incoming`, as `docker cp` would.
    pub(crate) fn stage(&self, files: &[(&str, &str)]) {
        for (name, content) in files {
            let path = self.incoming().join(name);

            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
    }

    pub(crate) fn stage_single(&self) {
        self.stage(&[
            ("review.json", SINGLE),
            ("index.html", MOCKUP),
            ("shot.png", "png"),
            ("spec.md", "# Spec\n"),
        ]);
    }

    pub(crate) fn stage_variants(&self) {
        self.stage(&[
            ("review.json", VARIANTS),
            ("a/index.html", MOCKUP),
            ("b/index.html", MOCKUP),
            ("old.png", "png"),
        ]);
    }

    /// Stages SINGLE with the mockups `m0.html` to `m9.html` added, enough files for 200 areas.
    pub(crate) fn stage_many(&self) {
        let mut manifest: Value = serde_json::from_str(SINGLE).unwrap();

        self.stage_single();

        for i in 0..10 {
            let file = format!("m{i}.html");

            manifest["artifacts"]
                .as_array_mut()
                .unwrap()
                .push(json!({"file": file, "stage": "final", "title": format!("Mockup {i}")}));
            self.stage(&[(&file, MOCKUP)]);
        }

        self.stage(&[("review.json", &manifest.to_string())]);
    }

    pub(crate) fn ctl(&self, op: &str) -> Output {
        ctl_in(&self.data, op).output().unwrap()
    }

    pub(crate) fn spawn_ctl(&self, op: &str) -> Child {
        ctl_in(&self.data, op)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    pub(crate) fn publish(&self) -> u64 {
        let out = self.ctl("publish");

        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        String::from_utf8(out.stdout)
            .unwrap()
            .strip_suffix('\n')
            .unwrap()
            .parse()
            .unwrap()
    }

    /// Waits up to 10 seconds until the server has taken `count` waits in all.
    pub(crate) fn await_waits(&self, count: usize) {
        assert!(
            wait_until(|| self.stderr().matches(WAIT_STARTED).count() >= count, 10),
            "the server took fewer than {count} waits: {}",
            self.stderr()
        );
    }

    pub(crate) fn incoming_is_empty(&self) -> bool {
        fs::read_dir(self.incoming()).unwrap().next().is_none()
    }

    /// Waits up to 10 seconds for the server to exit and its stderr to close.
    pub(crate) fn wait(&mut self) -> ExitStatus {
        let mut status = None;

        assert!(
            wait_until(
                || {
                    status = self.child.try_wait().unwrap();
                    status.is_some()
                },
                10
            ),
            "the server did not exit"
        );

        let stderr = self.stderr.take_reader();

        assert!(
            wait_until(|| stderr.is_finished(), 10),
            "stderr stayed open"
        );
        stderr.join().unwrap();

        status.unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let pid = Pid::from_raw(self.child.id() as i32);

            // A server a failed test left stopped would never act on the SIGTERM.
            let _ = kill(pid, Signal::SIGCONT);
            // The server may have exited since the check; then there is nothing to end.
            let _ = kill(pid, Signal::SIGTERM);
            // Reaping is best effort in a drop, which must not panic.
            let _ = self.child.wait();
        }

        // The directory may be gone already; a leftover in /tmp harms no other test.
        let _ = fs::remove_dir_all(&self.data);
    }
}

pub(crate) fn ctl_in(data: &Path, op: &str) -> Command {
    let mut command = Command::new(SERVER);

    command
        .args(["ctl", op])
        .env("DR_DATA", data)
        .env_remove("DR_SOCKET")
        .env_remove("DR_TOKEN")
        .stdin(Stdio::null());

    command
}

/// The one line a `ctl wait` printed, which must end within 10 seconds.
pub(crate) fn result_line(mut child: Child) -> Value {
    assert!(
        wait_until(|| child.try_wait().unwrap().is_some(), 10),
        "the wait did not end"
    );

    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.ends_with('\n'), "{stdout:?}");
    assert_eq!(stdout.matches('\n').count(), 1, "{stdout:?}");

    serde_json::from_str(&stdout).unwrap()
}

pub(crate) fn shell_csp(frame: &str) -> String {
    format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src {frame}; frame-src {frame}; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"
    )
}
