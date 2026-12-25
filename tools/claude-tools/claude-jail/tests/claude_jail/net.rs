use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};

use nix::sched::CloneFlags;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use test_support::WAIT;

use crate::fixture::{
    CLAUDE_JAIL, enter, exit, fake, identity_maps, no_userns_mounts, scratch, signal,
};

const PORT: u16 = 63342;

const FAKE_RELAY: &str = r#"#!/bin/sh
echo "$$ $*" >> '@log@'
exec sleep 600
"#;
const FAKE_NSENTER: &str = r#"#!/bin/sh
readlink /proc/self/fd/0 >> '@base@/nsenter-stdin.log'
echo "$$ $*" >> '@log@'
exec sleep 600
"#;
const FAKE_PASTA: &str = r#"#!/bin/sh
readlink /proc/self/fd/0 >> '@base@/pasta-stdin.log'
echo "$*" >> '@log@'
exit "$(cat '@base@/pasta-exit')"
"#;

struct Fixture {
    base: PathBuf,
    ide: PathBuf,
    rt: PathBuf,
    config: PathBuf,
    jail: Child,
    owner: String,
    others: Vec<Child>,
}

impl Fixture {
    fn new() -> Self {
        let base = scratch();
        let ide = base.join("home/.claude/ide");
        let config = base.join("config.json");
        let (jail, owner) = jail();

        fs::create_dir_all(&ide).unwrap();
        fs::write(base.join("pasta-exit"), "0").unwrap();

        for (name, script) in [
            ("pasta", FAKE_PASTA),
            ("socat", FAKE_RELAY),
            ("nsenter", FAKE_NSENTER),
        ] {
            let log = base.join(format!("{name}.log"));

            fake(
                &base,
                name,
                &script.replace("@log@", &log.to_string_lossy()),
            );
        }

        fs::write(
            &config,
            serde_json::json!({
                "pasta": base.join("pasta"),
                "socat": base.join("socat"),
                "nsenter": base.join("nsenter"),
                "forwardTcp": "29000-29999,18317",
                "dnsForward": "169.254.1.1",
            })
            .to_string(),
        )
        .unwrap();

        Self {
            rt: base.join("rt"),
            jail,
            owner,
            others: Vec::new(),
            base,
            ide,
            config,
        }
    }

    fn start(&mut self) -> Child {
        self.start_with(&[])
    }

    fn start_with(&mut self, options: &[&str]) -> Child {
        let child = Command::new(CLAUDE_JAIL)
            .arg("net")
            .args(options)
            .arg(&self.config)
            .arg(&self.rt)
            .arg(self.jail.id().to_string())
            .env("HOME", self.base.join("home"))
            .stderr(File::create(self.base.join("stderr")).unwrap())
            .spawn()
            .unwrap();

        assert!(
            test_support::wait_until(|| !self.log("pasta").is_empty(), WAIT),
            "no pasta"
        );

        child
    }

    fn ide(&mut self) -> u32 {
        let ide = sleeper();
        let pid = ide.id();

        self.others.push(ide);

        pid
    }

    fn lock(&self, port: u16, pid: u32) {
        fs::write(
            self.ide.join(format!("{port}.lock")),
            format!(r#"{{"pid": {pid}, "port": {port}, "authToken": "x"}}"#),
        )
        .unwrap();
    }

    fn log(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.base.join(format!("{name}.log")))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn relays(&self, port: u16) -> Vec<(i32, i32)> {
        let pids = |name: &str, needle: &str| -> Vec<i32> {
            self.log(name)
                .iter()
                .filter(|line| line.contains(needle))
                .map(|line| line.split(' ').next().unwrap().parse().unwrap())
                .collect()
        };
        let host = pids("socat", &format!(" TCP:127.0.0.1:{port}"));
        let jail = pids("nsenter", &format!(" TCP-LISTEN:{port},"));

        host.into_iter().zip(jail).collect()
    }

    fn wait_relays(&self, port: u16, count: usize) -> Vec<(i32, i32)> {
        assert!(
            test_support::wait_until(|| self.relays(port).len() >= count, WAIT),
            "no relay start"
        );

        let relays = self.relays(port);

        assert_eq!(relays.len(), count, "{relays:?}");

        relays
    }

    fn stderr(&self) -> String {
        fs::read_to_string(self.base.join("stderr")).unwrap_or_default()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let logged: Vec<(i32, i32)> = self.relays(PORT);

        for (host, jail) in logged {
            signal(host, Signal::SIGKILL);
            signal(jail, Signal::SIGKILL);
        }

        for child in [&mut self.jail].into_iter().chain(&mut self.others) {
            let _ = child.kill();
            let _ = child.wait();
        }

        let _ = fs::remove_dir_all(&self.base);
    }
}

fn sleeper() -> Child {
    Command::new("sleep").arg("600").spawn().unwrap()
}

// `check` nests the jail's process in a user namespace that pasta and nsenter must not be given.
fn jail() -> (Child, String) {
    let maps = identity_maps();
    let mut command = Command::new("sh");

    command
        .args([
            "-c",
            "readlink /proc/self/ns/user; exec \"$0\" check -- sleep 600",
        ])
        .arg(CLAUDE_JAIL)
        .stdout(Stdio::piped());
    // SAFETY: `enter` only makes syscalls on data built before the fork.
    unsafe {
        command
            .pre_exec(move || enter(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNET, &maps));
    }

    let mut jail = command.spawn().unwrap();
    let mut owner = String::new();

    BufReader::new(jail.stdout.take().unwrap())
        .read_line(&mut owner)
        .unwrap();

    let owner = owner.trim_end().to_owned();
    let user = format!("/proc/{}/ns/user", jail.id());

    assert!(
        test_support::wait_until(
            || fs::read_link(&user).is_ok_and(|ns| ns != Path::new(&owner)),
            WAIT
        ),
        "no nested user namespace"
    );

    (jail, owner)
}

fn is_alive(pid: i32) -> bool {
    kill(Pid::from_raw(pid), None).is_ok()
}

fn stop(mut net: Child) -> ExitStatus {
    signal(net.id() as i32, Signal::SIGTERM);

    exit(&mut net)
}

fn assert_stopped(relays: &[(i32, i32)]) {
    for &(host, jail) in relays {
        assert!(
            test_support::wait_until(|| !is_alive(host) && !is_alive(jail), WAIT),
            "no relay stop"
        );
    }
}

#[test]
fn attaches_pasta_and_relays_live_locks() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();
    let mut dead = sleeper();
    let dead_pid = dead.id();

    dead.kill().unwrap();
    dead.wait().unwrap();
    f.lock(PORT, ide);
    f.lock(PORT + 1, dead_pid);

    let net = f.start();
    let jail = f.jail.id();
    let rt = f.rt.display();

    assert_eq!(
        f.log("pasta"),
        [format!(
            "--config-net --quiet -t none -u none -U none -T 29000-29999,18317 \
             --map-host-loopback none --dns-forward 169.254.1.1 \
             --netns /proc/{jail}/ns/net --userns /proc/self/fd/0 -P {rt}/pasta.pid"
        )]
    );
    assert_eq!(f.log("pasta-stdin"), [f.owner.clone()]);
    assert!(f.rt.is_dir());

    let relays = f.wait_relays(PORT, 1);
    let socat = f.base.join("socat");

    assert_eq!(
        f.log("socat"),
        [format!(
            "{} UNIX-LISTEN:{rt}/{PORT}.sock,fork TCP:127.0.0.1:{PORT}",
            relays[0].0
        )]
    );
    assert_eq!(
        f.log("nsenter"),
        [format!(
            "{} --user=/proc/self/fd/0 --net=/proc/{jail}/ns/net --preserve-credentials {} \
             TCP-LISTEN:{PORT},bind=127.0.0.1,reuseaddr,fork UNIX-CONNECT:{rt}/{PORT}.sock",
            relays[0].1,
            socat.display()
        )]
    );
    assert_eq!(f.log("nsenter-stdin"), [f.owner.clone()]);

    assert!(stop(net).success(), "{}", f.stderr());
}

#[test]
fn drops_a_relay_when_its_lock_goes_away() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();

    f.lock(PORT, ide);

    let net = f.start();
    let relays = f.wait_relays(PORT, 1);
    let sock = f.rt.join(format!("{PORT}.sock"));

    fs::write(&sock, "").unwrap();
    fs::remove_file(f.ide.join(format!("{PORT}.lock"))).unwrap();
    assert_stopped(&relays);
    assert!(
        test_support::wait_until(|| !sock.exists(), WAIT),
        "no socket removal"
    );
    assert!(stop(net).success(), "{}", f.stderr());
}

#[test]
fn drops_a_relay_when_the_ide_exits() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();

    f.lock(PORT, ide);

    let net = f.start();
    let relays = f.wait_relays(PORT, 1);

    f.others[0].kill().unwrap();
    f.others[0].wait().unwrap();
    assert_stopped(&relays);
    assert_eq!(f.relays(PORT).len(), 1);
    assert!(stop(net).success(), "{}", f.stderr());
}

#[test]
fn restarts_a_relay_when_either_side_dies() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();

    f.lock(PORT, ide);

    let net = f.start();
    let first = f.wait_relays(PORT, 1);

    signal(first[0].0, Signal::SIGKILL);
    assert_stopped(&first);

    let second = f.wait_relays(PORT, 2);

    signal(second[1].1, Signal::SIGKILL);
    assert_stopped(&second[1..]);
    f.wait_relays(PORT, 3);
    assert!(stop(net).success(), "{}", f.stderr());
}

#[test]
fn exits_and_cleans_up_when_the_jail_exits() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();

    f.lock(PORT, ide);

    let mut net = f.start();
    let relays = f.wait_relays(PORT, 1);

    f.jail.kill().unwrap();
    f.jail.wait().unwrap();

    assert!(exit(&mut net).success(), "{}", f.stderr());
    assert!(!f.rt.exists());
    assert_stopped(&relays);
}

#[test]
fn cleans_up_on_sigterm() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();

    f.lock(PORT, ide);

    let net = f.start();
    let relays = f.wait_relays(PORT, 1);

    assert!(stop(net).success(), "{}", f.stderr());
    assert!(!f.rt.exists());
    assert_stopped(&relays);
}

#[test]
fn without_the_ide_relay_it_ends_once_pasta_is_attached() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();

    f.lock(PORT, ide);

    for code in [0, 1] {
        fs::write(f.base.join("pasta-exit"), code.to_string()).unwrap();

        let mut net = f.start_with(&["--no-ide"]);

        assert_eq!(exit(&mut net).code(), Some(code), "{}", f.stderr());
    }

    assert_eq!(f.log("pasta").len(), 2);
    assert!(is_alive(f.jail.id() as i32));
    assert!(f.log("socat").is_empty() && f.log("nsenter").is_empty());
    assert!(!f.rt.exists());
}

#[test]
fn a_failed_pasta_is_fatal() {
    if no_userns_mounts() {
        return;
    }

    let mut f = Fixture::new();
    let ide = f.ide();

    f.lock(PORT, ide);
    fs::write(f.base.join("pasta-exit"), "3").unwrap();

    let mut net = f.start();
    let status = exit(&mut net);

    assert_eq!(status.code(), Some(1));
    assert!(f.stderr().contains("pasta failed"), "{}", f.stderr());
    assert!(!f.rt.exists());
    assert!(f.log("socat").is_empty());
}

#[test]
fn rejects_bad_arguments() {
    let base = scratch();
    let config = base.join("config");
    let rt = base.join("rt");
    let (config, rt) = (config.to_str().unwrap(), rt.to_str().unwrap());

    for (args, problem) in [
        (vec![], "<CONFIG>"),
        (vec!["--help"], "'--help'"),
        (vec!["run", config, rt, "1"], "'run'"),
        (vec!["net", config, rt], "<JAIL_PID>"),
        (vec!["net", config, rt, "0"], "'0'"),
        (vec!["net", config, rt, "+1"], "'+1'"),
        (vec!["net", config, rt, "1", "extra"], "'extra'"),
    ] {
        let output = Command::new(CLAUDE_JAIL).args(&args).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(stderr.starts_with("error: "), "{args:?}: {stderr}");
        assert!(stderr.contains(problem), "{args:?}: {stderr}");
    }
}
