//! The provider preset of a launch, and the gateway it may route through.

use std::fs::File;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, thread};

use host_service::task;

use crate::config::{Config, Preset, setting};
use crate::exit::fatal;
use crate::held::{Kind, guard};
use crate::jail::TICK;
use crate::root::resolved;

const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const GATEWAY_TRIES: u32 = 50;

pub(crate) fn preset<'a>(
    config: &'a Config,
    home: &Path,
    role: &str,
) -> (&'a Preset, Option<(PathBuf, File)>) {
    let requested = match setting(task::ENV_GATEWAY, "").as_str() {
        "" => None,
        "0" => Some(false),
        "1" => Some(true),
        _ => fatal("CLAUDE_GATEWAY must be 0, 1 or unset."),
    };

    let name = setting(task::ENV_PRESET, task::DEFAULT_PRESET);
    let Some(preset) = config.presets.get(&name) else {
        let names = config
            .presets
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();

        let hint = if config.presets.contains_key("hetzner") {
            ""
        } else {
            " The hetzner preset exists only when claude.hetzner.keyFile is set."
        };

        fatal(&format!(
            "CLAUDE_PRESET {name:?} is not a preset; choose one of {} or unset it.{hint}",
            names.join(", ")
        ));
    };

    // A child session inherits CLAUDE_GATEWAY from its task, whatever preset its launch names.
    if preset.gateway && requested == Some(true) && role != "child" {
        fatal(&format!(
            "CLAUDE_GATEWAY=1 and the {name} preset route through the gateway to different \
             upstream accounts; set CLAUDE_GATEWAY=0 or unset CLAUDE_PRESET."
        ));
    }

    let key = (preset.gateway || requested.unwrap_or(config.gateway_default)).then(|| {
        let key = home.join(".local/state/claude-gateway/api-key");
        let file = start_gateway(config, &key, preset.gateway.then_some(name.as_str()));

        (key, file)
    });

    (preset, key)
}

fn start_gateway(config: &Config, key: &Path, preset: Option<&str>) -> File {
    let port = config.gateway_port;
    let (command, fallback) = match preset {
        None => (
            "login",
            "set CLAUDE_GATEWAY=0 to use the org login".to_owned(),
        ),
        Some(name) => (
            "key",
            format!("unset CLAUDE_PRESET or choose a preset other than {name}"),
        ),
    };

    if fs::symlink_metadata(key).is_err() {
        fatal(&format!(
            "no gateway key; run claude-gateway {command} outside the jail; or {fallback}."
        ));
    }

    // The gateway could put a link to a secret of the host there; a link above its directory is
    // the user's own.
    let (_, file) = guard(
        resolved(key.parent().unwrap_or(key)).join("api-key"),
        Kind::File,
    );

    if preset.is_none() && !has_claude_account(&key.with_file_name("auth")) {
        fatal(&format!(
            "no Claude account is signed in to claude-gateway; run claude-gateway {command} outside the jail; or {fallback}."
        ));
    }

    if !config.systemctl(&["--user", "start", "claude-gateway"]) {
        fatal(&format!(
            "cannot start claude-gateway; check that the home-manager config is switched, or see journalctl --user -u claude-gateway and run systemctl --user reset-failed claude-gateway; or {fallback}."
        ));
    }

    for _ in 0..GATEWAY_TRIES {
        if config.systemctl(&["--user", "is-active", "--quiet", "claude-gateway"]) && answers(port)
        {
            return file;
        }

        thread::sleep(TICK);
    }

    fatal(&format!(
        "claude-gateway did not answer on 127.0.0.1:{port}; see journalctl --user -u claude-gateway; or {fallback}."
    ));
}

// CLIProxyAPI stores each Claude login as claude-<account>.json, so the name tells without
// opening a file that holds a token.
fn has_claude_account(auth: &Path) -> bool {
    fs::read_dir(auth).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();

            name.starts_with("claude-") && name.ends_with(".json") && entry.path().is_file()
        })
    })
}

fn answers(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, PROBE_TIMEOUT) else {
        return false;
    };
    let request = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let mut status = [0; 5];

    stream.set_read_timeout(Some(PROBE_TIMEOUT)).is_ok()
        && stream.set_write_timeout(Some(PROBE_TIMEOUT)).is_ok()
        && stream.write_all(request.as_bytes()).is_ok()
        && stream.read_exact(&mut status).is_ok()
        && status == *b"HTTP/"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn server(reply: &'static [u8]) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 1024]);
                let _ = stream.write_all(reply);
            }
        });

        port
    }

    #[test]
    fn gateway_probe_takes_any_http_status() {
        let unavailable = server(b"HTTP/1.1 503 Service Unavailable\r\n\r\n");
        let ok = server(b"HTTP/1.0 200 OK\r\n\r\n");
        let rtsp = server(b"RTSP/1.0 200 OK\r\n\r\n");
        let ssh = server(b"SSH-2.0-OpenSSH_9.9\r\n");
        // Taken after the servers bound theirs, so it cannot be one of them.
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();

        assert!(answers(unavailable));
        assert!(answers(ok));
        assert!(!answers(rtsp));
        assert!(!answers(ssh));
        assert!(!answers(closed));
    }
}
