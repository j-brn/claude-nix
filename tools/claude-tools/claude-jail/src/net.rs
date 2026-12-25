//! `claude-jail net` attaches pasta to the jail's network namespace and relays each live
//! JetBrains `/ide` port into it until the jail's main process exits or a signal arrives; with
//! `--no-ide` it only attaches pasta.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;
use std::{env, fs, io, process};

use anyhow::{Context, bail};
use clap::Parser;
use nix::libc;
use nix::sys::signal;
use nix::unistd::Pid;
use serde::Deserialize;
use serde_json::Value;

const SCAN: Duration = Duration::from_secs(2);
// Stdin carries the user namespace that owns the jail's netns.
const OWNER: &str = "/proc/self/fd/0";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    pasta: PathBuf,
    socat: PathBuf,
    nsenter: PathBuf,
    forward_tcp: String,
    dns_forward: String,
}

struct Relay {
    sock: PathBuf,
    children: Vec<Child>,
}

impl Relay {
    fn is_running(&mut self) -> bool {
        self.children
            .iter_mut()
            .all(|child| matches!(child.try_wait(), Ok(None)))
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        for child in &mut self.children {
            stop(child);
        }

        let _ = fs::remove_file(&self.sock);
    }
}

#[derive(Parser)]
#[command(bin_name = "claude-jail net")]
struct Cli {
    /// Exits once pasta is attached, without a relay for the JetBrains `/ide` ports.
    #[arg(long)]
    no_ide: bool,
    config: PathBuf,
    runtime_dir: PathBuf,
    #[arg(value_parser = pid)]
    jail_pid: Pid,
}

struct Net {
    config: Config,
    ide: Option<PathBuf>,
    rt: PathBuf,
    jail: Pid,
    owner: OwnedFd,
}

impl Net {
    fn run(&self, wake: &mut UnixStream) -> anyhow::Result<()> {
        let status = self
            .pasta()
            .stdin(
                self.owner
                    .try_clone()
                    .context("the jail's user namespace")?,
            )
            .status()
            .context("pasta")?;

        if !status.success() {
            bail!("pasta failed: {status}");
        }

        // pasta runs on in the background until the jail's main process is gone.
        let Some(ide) = &self.ide else {
            return Ok(());
        };
        let mut relays: BTreeMap<u16, Relay> = BTreeMap::new();

        while is_alive(self.jail) {
            let live = live_ports(ide);

            for &port in &live {
                if let Entry::Vacant(slot) = relays.entry(port) {
                    match self.start(port) {
                        Ok(relay) => {
                            slot.insert(relay);
                        }
                        Err(e) => eprintln!("claude-jail: relay for port {port}: {e:#}"),
                    }
                }
            }

            // A dropped relay is started again by the next scan if its port is still live.
            relays.retain(|port, relay| live.contains(port) && relay.is_running());

            match wake.read(&mut [0; 1]) {
                Ok(_) => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e).context("signal stream"),
            }
        }

        Ok(())
    }

    fn start(&self, port: u16) -> anyhow::Result<Relay> {
        let mut relay = Relay {
            sock: self.sock(port),
            children: Vec::new(),
        };

        relay.children.push(self.host_relay(port).spawn()?);
        relay.children.push(
            self.jail_relay(port)
                .stdin(
                    self.owner
                        .try_clone()
                        .context("the jail's user namespace")?,
                )
                .spawn()?,
        );

        Ok(relay)
    }

    fn pasta(&self) -> Command {
        let mut pasta = Command::new(&self.config.pasta);

        pasta
            .args(["--config-net", "--quiet", "-t", "none", "-u", "none"])
            .args(["-U", "none", "-T"])
            .arg(&self.config.forward_tcp)
            .args(["--map-host-loopback", "none", "--dns-forward"])
            .arg(&self.config.dns_forward)
            .arg("--netns")
            .arg(format!("/proc/{}/ns/net", self.jail))
            // pasta closes every other inherited descriptor before it opens this path.
            .args(["--userns", OWNER])
            .arg("-P")
            .arg(self.rt.join("pasta.pid"));

        pasta
    }

    fn host_relay(&self, port: u16) -> Command {
        let mut listen = OsString::from("UNIX-LISTEN:");
        let mut socat = Command::new(&self.config.socat);

        listen.push(self.sock(port));
        listen.push(",fork");
        socat.arg(listen).arg(format!("TCP:127.0.0.1:{port}"));

        socat
    }

    fn jail_relay(&self, port: u16) -> Command {
        let mut connect = OsString::from("UNIX-CONNECT:");
        let mut nsenter = Command::new(&self.config.nsenter);

        connect.push(self.sock(port));
        nsenter
            .arg(format!("--user={OWNER}"))
            .arg(format!("--net=/proc/{}/ns/net", self.jail))
            .arg("--preserve-credentials")
            .arg(&self.config.socat)
            .arg(format!("TCP-LISTEN:{port},bind=127.0.0.1,reuseaddr,fork"))
            .arg(connect);

        nsenter
    }

    fn sock(&self, port: u16) -> PathBuf {
        self.rt.join(format!("{port}.sock"))
    }
}

pub(crate) fn main(args: &[OsString]) -> ! {
    let args = Cli::parse_from(args);
    let rt = args.runtime_dir.as_path();
    let result = net(&args.config, rt, args.jail_pid, !args.no_ide);

    match fs::remove_dir_all(rt) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            eprintln!("claude-jail: removing {}: {e}", rt.display());
        }
        _ => {}
    }

    if let Err(e) = result {
        eprintln!("claude-jail: {e:#}");
        process::exit(1);
    }

    process::exit(0);
}

fn net(config: &Path, rt: &Path, jail: Pid, ide: bool) -> anyhow::Result<()> {
    let mut wake = host_service::shutdown_signals().context("signals")?;
    let config: Config = crate::config::load(config)?;
    let home = env::var_os("HOME").context("HOME is not set")?;

    fs::create_dir_all(rt).with_context(|| rt.display().to_string())?;
    wake.set_read_timeout(Some(SCAN)).context("signal stream")?;

    Net {
        config,
        ide: ide.then(|| Path::new(&home).join(".claude/ide")),
        rt: rt.to_path_buf(),
        jail,
        owner: owner(jail).context("the jail's user namespace")?,
    }
    .run(&mut wake)
}

// The jail's own user namespace is a nested one without capabilities over its netns, so pasta
// and the relay join the namespace that owns the netns.
fn owner(jail: Pid) -> io::Result<OwnedFd> {
    let netns = File::open(format!("/proc/{jail}/ns/net"))?;
    // SAFETY: NS_GET_USERNS takes no argument and returns a new descriptor or -1.
    let fd = unsafe { libc::ioctl(netns.as_raw_fd(), libc::NS_GET_USERNS) };

    if fd < 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: the ioctl returned a fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub(crate) fn is_alive(pid: Pid) -> bool {
    signal::kill(pid, None).is_ok()
}

fn live_ports(dir: &Path) -> BTreeSet<u16> {
    let Ok(entries) = fs::read_dir(dir) else {
        return BTreeSet::new();
    };

    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let port = lock_port(&entry.file_name())?;
            let pid = ide_pid(&fs::read(entry.path()).ok()?)?;

            is_alive(pid).then_some(port)
        })
        .collect()
}

fn lock_port(name: &OsStr) -> Option<u16> {
    let port = name.to_str()?.strip_suffix(".lock")?;

    if port.starts_with('0') || !is_digits(port) {
        return None;
    }

    port.parse().ok()
}

fn ide_pid(lock: &[u8]) -> Option<Pid> {
    let value: Value = serde_json::from_slice(lock).ok()?;

    match value.get("pid")? {
        Value::Number(number) => parse_pid(&number.to_string()),
        Value::String(text) => parse_pid(text),
        _ => None,
    }
}

fn pid(text: &str) -> Result<Pid, &'static str> {
    parse_pid(text).ok_or("not a positive process ID")
}

pub(crate) fn parse_pid(text: &str) -> Option<Pid> {
    if !is_digits(text) {
        return None;
    }

    text.parse().ok().filter(|&pid| pid > 0).map(Pid::from_raw)
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn net() -> Net {
        Net {
            config: Config {
                pasta: "/run/wrappers/bin/claude-pasta".into(),
                socat: "/store/socat".into(),
                nsenter: "/store/nsenter".into(),
                forward_tcp: "29000-29999,18317".into(),
                dns_forward: "169.254.1.1".into(),
            },
            ide: None,
            rt: "/run/user/1000/claude-net/claude-jail-7".into(),
            jail: Pid::from_raw(4242),
            owner: File::open("/dev/null").unwrap().into(),
        }
    }

    fn argv(command: &Command) -> Vec<&OsStr> {
        let mut argv: Vec<&OsStr> = vec![command.get_program()];

        argv.extend(command.get_args());

        argv
    }

    #[test]
    fn pasta_attaches_to_the_jail_with_the_allow_lists() {
        let net = net();

        assert_eq!(
            argv(&net.pasta()),
            [
                "/run/wrappers/bin/claude-pasta",
                "--config-net",
                "--quiet",
                "-t",
                "none",
                "-u",
                "none",
                "-U",
                "none",
                "-T",
                "29000-29999,18317",
                "--map-host-loopback",
                "none",
                "--dns-forward",
                "169.254.1.1",
                "--netns",
                "/proc/4242/ns/net",
                "--userns",
                "/proc/self/fd/0",
                "-P",
                "/run/user/1000/claude-net/claude-jail-7/pasta.pid",
            ]
        );
    }

    #[test]
    fn relays_meet_at_the_port_socket() {
        let net = net();

        assert_eq!(
            argv(&net.host_relay(63342)),
            [
                "/store/socat",
                "UNIX-LISTEN:/run/user/1000/claude-net/claude-jail-7/63342.sock,fork",
                "TCP:127.0.0.1:63342",
            ]
        );
        assert_eq!(
            argv(&net.jail_relay(63342)),
            [
                "/store/nsenter",
                "--user=/proc/self/fd/0",
                "--net=/proc/4242/ns/net",
                "--preserve-credentials",
                "/store/socat",
                "TCP-LISTEN:63342,bind=127.0.0.1,reuseaddr,fork",
                "UNIX-CONNECT:/run/user/1000/claude-net/claude-jail-7/63342.sock",
            ]
        );
    }

    #[test]
    fn lock_names_are_ports() {
        assert_eq!(lock_port(OsStr::new("63342.lock")), Some(63342));
        assert_eq!(lock_port(OsStr::new("1.lock")), Some(1));

        for name in [
            "0.lock",
            "012.lock",
            "12a.lock",
            "+12.lock",
            ".lock",
            "12.lock.bak",
            "12",
            "65536.lock",
        ] {
            assert_eq!(lock_port(OsStr::new(name)), None, "{name}");
        }
    }

    #[test]
    fn lock_pid_must_be_digits() {
        assert_eq!(
            ide_pid(br#"{"pid": 123, "port": 63342}"#),
            Some(Pid::from_raw(123))
        );
        assert_eq!(ide_pid(br#"{"pid": "123"}"#), Some(Pid::from_raw(123)));

        for lock in [
            r#"{"pid": "12a"}"#,
            r#"{"pid": "+12"}"#,
            r#"{"pid": " 12"}"#,
            r#"{"pid": -1}"#,
            r#"{"pid": 1.5}"#,
            r#"{"pid": 0}"#,
            r#"{"pid": 99999999999}"#,
            r#"{"pid": null}"#,
            r#"{"pid": true}"#,
            r#"{"port": 63342}"#,
            r#"[123]"#,
            r#"{"pid": 123"#,
            "",
        ] {
            assert_eq!(ide_pid(lock.as_bytes()), None, "{lock}");
        }
    }

    #[test]
    fn only_regular_lock_files_of_live_processes_count() {
        // CARGO_TARGET_TMPDIR is set only for integration tests; nothing here is
        // executed, so a noexec /tmp is fine.
        let dir = env::temp_dir().join(format!("claude-jail-unit-{}", process::id()));
        let live = format!(r#"{{"pid": {}}}"#, process::id());

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("101.lock"), &live).unwrap();
        fs::write(dir.join("102.lock"), r#"{"pid": "x"}"#).unwrap();
        fs::write(dir.join("0.lock"), &live).unwrap();
        fs::write(dir.join("12a.lock"), &live).unwrap();
        fs::create_dir(dir.join("103.lock")).unwrap();
        symlink(dir.join("101.lock"), dir.join("104.lock")).unwrap();

        let ports = live_ports(&dir);

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(ports, BTreeSet::from([101]));
        assert!(live_ports(&dir).is_empty());
    }
}
