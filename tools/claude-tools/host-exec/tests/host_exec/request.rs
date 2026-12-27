use std::io::Read;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::time::{Duration, Instant};
use std::{fs, thread};

use test_support::{bash, wait_until};

use crate::fixture::{
    Broker, DENIED, HOST_EXEC, HOST_RUN, REASON, UNIT, finished, line, reply, request, run, text,
};

const REFUSED: &str = "host-run: refused, another host prompt is open\n";

#[test]
fn cwd_in_a_listed_root_outside_the_root_refused() {
    let b = Broker::start();
    let extra = b.root.with_file_name("extra");

    assert_eq!(
        b.exchange(&request("true", &extra.display().to_string())),
        reply(
            125,
            "",
            &format!("host-run: cwd not shared with host; cd into {}\n", b.root())
        )
    );
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn second_request_during_open_prompt_refused() {
    let b = Broker::start();

    b.zenity.hold_prompt();

    thread::scope(|s| {
        let first = s.spawn(|| b.exchange(&request("echo first", &b.root())));

        assert!(b.zenity.entered());
        assert_eq!(b.host_run("echo second"), run(125, "", REFUSED));
        assert_eq!(
            b.exchange(&request("true", "/missing")),
            reply(125, "", REFUSED)
        );
        b.zenity.set("release", "");
        assert_eq!(first.join().unwrap(), reply(0, "first\n", ""));
    });
    assert!(
        b.log.last_log(&format!("{UNIT} exit 0 cmd=\"echo first\"")),
        "{:?}",
        b.log.lines()
    );
    assert_eq!(
        b.log.lines()[..2],
        [
            format!("{UNIT} refused reason=prompt-open"),
            format!("{UNIT} refused reason=prompt-open")
        ]
    );
}

#[test]
fn no_display_denies() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    });

    assert_eq!(b.host_run("true"), run(125, "", DENIED));
    let denied = format!("{UNIT} denied ");

    assert!(wait_until(
        || b.log.lines().last().is_some_and(|l| l.starts_with(&denied)),
        5
    ));
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn bad_cmd_refused_without_prompt() {
    let b = Broker::start();
    let long = "x".repeat(1001);

    for cmd in ["\u{1b}", "a\nb", "a\tb", "a\u{202e}b", "\u{430}", "", &long] {
        let (code, out, err) = b.host_run(cmd);

        assert!(
            code == 125 && out.is_empty() && err.starts_with("host-run: "),
            "{cmd:?} {err}"
        );
    }
    assert!(b.zenity.prompts().is_empty());
    assert!(
        wait_until(|| b.log.lines().len() == 7, 5),
        "{:?}",
        b.log.lines()
    );
    let escape = concat!("\\", "u001b");

    assert_eq!(
        b.log.lines()[0],
        format!("{UNIT} invalid reason=control-char cmd=\"{escape}\"")
    );
    assert_eq!(
        b.log.lines()[6],
        format!("{UNIT} invalid reason=length cmd=\"{}\"", "x".repeat(200))
    );
}

#[test]
fn bad_request_refused_without_prompt() {
    let b = Broker::start();
    let root = b.root();
    let long = format!("{root}/{}/{}", "d".repeat(200), "d".repeat(100));

    fs::create_dir_all(&long).unwrap();
    symlink("/", b.path("up")).unwrap();
    fs::create_dir(b.path("a\nb")).unwrap();
    symlink(b.path("a\nb"), b.path("nl")).unwrap();
    let cases = [
        (request("true", "relative"), "cwd-outside"),
        (request("true", &b.path("missing")), "cwd-missing"),
        (request("true", "/"), "cwd-outside"),
        (request("true", &b.path("up")), "cwd-outside"),
        (request("true", &b.path("nl")), "control-char"),
        (request("true", &long), "cwd-length"),
        (
            line(serde_json::json!({ "cmd": "true", "cwd": root, "reason": REASON, "x": 1 })),
            "json",
        ),
        (
            line(serde_json::json!({ "cmd": ["true"], "cwd": root, "reason": REASON })),
            "json",
        ),
        (line(serde_json::json!(["true", root, REASON])), "json"),
        (
            format!("{{\"cmd\": \"true\", \"cmd\": \"false\", \"cwd\": \"{root}\", \"reason\": \"{REASON}\"}}\n")
                .into_bytes(),
            "json",
        ),
        (line(serde_json::json!(["list"])), "json"),
        (b"hello\n".to_vec(), "json"),
        ([vec![b'x'; 4999], b"\n".to_vec()].concat(), "length"),
    ];

    for (count, (raw, reason)) in cases.iter().enumerate() {
        let (code, out, err) = b.exchange(raw);

        assert!(
            code == Some(125) && out.is_empty() && err.starts_with("host-run: "),
            "{reason} {err}"
        );
        assert!(
            wait_until(|| b.log.lines().len() == count + 1, 5),
            "{:?}",
            b.log.lines()
        );
        let prefix = format!("{UNIT} invalid reason={reason} cmd=");

        assert!(
            b.log.lines()[count].starts_with(&prefix),
            "{:?}",
            b.log.lines()
        );
    }
    assert!(b.zenity.prompts().is_empty());
    let outside = format!("host-run: cwd not shared with host; cd into {root}\n");

    assert_eq!(b.exchange(&request("true", "/")).2, outside);
    assert_eq!(b.exchange(&request("true", "/missing")).2, outside);
    assert_eq!(
        b.exchange(&request("true", &long)).2,
        "host-run: cwd longer than 300 characters\n"
    );
}

#[test]
fn bad_reason_refused_without_prompt() {
    let b = Broker::start();
    let long = "x".repeat(121);
    let mut requests = vec![line(serde_json::json!({ "cmd": "true", "cwd": b.root() }))];

    for reason in [
        "",
        "too short",
        &long,
        "list the\nunits",
        "list the\tunits",
        "list the \u{202e}units",
        " list the units",
        "list the units ",
        "list the  units",
    ] {
        requests.push(line(
            serde_json::json!({ "cmd": "true", "cwd": b.root(), "reason": reason }),
        ));
    }

    for raw in &requests {
        let (code, out, err) = b.exchange(raw);

        assert!(
            code == Some(125)
                && out.is_empty()
                && err.starts_with("host-run: the reason must be 10 to 120 "),
            "{} {err}",
            text(raw)
        );
    }
    assert!(b.zenity.prompts().is_empty());

    let refused = format!("{UNIT} invalid reason=bad-reason cmd=\"true\"");

    assert!(
        wait_until(|| b.log.lines() == vec![refused.clone(); requests.len()], 5),
        "{:?}",
        b.log.lines()
    );
}

#[test]
fn shortest_reason_accepted() {
    let b = Broker::start();
    let raw = line(serde_json::json!({ "cmd": "true", "cwd": b.root(), "reason": "list units" }));

    assert_eq!(b.exchange(&raw), reply(0, "", ""));
}

#[test]
fn client_requires_a_reason_before_connecting() {
    let b = Broker::start();
    let out = Command::new(HOST_RUN)
        .arg("true")
        .env("CLAUDE_HOST_EXEC_SOCK", b.path("missing.sock"))
        .output()
        .unwrap();

    assert_eq!(
        finished(out),
        run(
            125,
            "",
            "host-run: state a reason: host-run --reason '<what it does and what for>' '<command>'\n"
        )
    );
}

#[test]
fn client_takes_a_reason_that_starts_with_a_hyphen() {
    let b = Broker::start();
    let reason = "--now restarts the unit";
    let out = Command::new(HOST_RUN)
        .args(["--reason", reason, "echo ran"])
        .current_dir(&b.root)
        .env("CLAUDE_HOST_EXEC_SOCK", &b.sock)
        .output()
        .unwrap();

    assert_eq!(finished(out), run(0, "ran\n", ""));
    assert!(b.zenity.prompts()[0].contains(&format!("\n» {reason}\n\n")));
}

#[test]
fn client_with_a_reason_and_no_command_starts_nothing() {
    let b = Broker::start();

    for cmd in ["touch marker", "--now"] {
        let out = Command::new(HOST_RUN)
            .args(["--reason", cmd])
            .current_dir(&b.root)
            .env("CLAUDE_HOST_EXEC_SOCK", &b.sock)
            .output()
            .unwrap();
        let (code, out, err) = finished(out);

        assert_eq!((code, &*out), (2, ""), "{err}");
        assert!(
            err.contains("required arguments were not provided") && err.contains("<CMD>"),
            "{err}"
        );
    }

    assert!(b.zenity.prompts().is_empty());
    assert!(b.log.lines().is_empty());
    assert!(!b.root.join("marker").exists());
}

#[test]
fn connection_limit() {
    let b = Broker::start();
    // The broker takes slots in accept order, so these hold all 16 before the request below.
    let idle: Vec<UnixStream> = (0..16)
        .map(|_| UnixStream::connect(&b.sock).unwrap())
        .collect();

    assert_eq!(
        b.exchange(&request("true", &b.root())),
        reply(125, "", "host-run: too many open connections\n")
    );
    assert!(
        b.log.logged(&format!("{UNIT} refused reason=connections")),
        "{:?}",
        b.log.lines()
    );
    drop(idle);
    let empty = format!("{UNIT} invalid reason=length cmd=\"\"");

    assert!(
        wait_until(
            || b.log.lines().iter().filter(|l| **l == empty).count() == 16,
            5
        ),
        "{:?}",
        b.log.lines()
    );
}

#[test]
fn silent_client_dropped_but_long_command_kept() {
    let b = Broker::start();

    thread::scope(|s| {
        let silent = s.spawn(|| {
            let start = Instant::now();
            let mut conn = UnixStream::connect(&b.sock).unwrap();
            let read = conn.read(&mut [0; 1]).unwrap();

            (read, start.elapsed())
        });
        assert_eq!(b.host_run("sleep 11; echo done"), run(0, "done\n", ""));
        let (read, elapsed) = silent.join().unwrap();

        assert_eq!(read, 0);
        assert!(
            Duration::from_secs(9) < elapsed && elapsed < Duration::from_secs(13),
            "{elapsed:?}"
        );
    });
}

#[test]
fn client_without_broker() {
    let b = Broker::start();

    for disabled in [
        b.client("true").env("CLAUDE_HOST_EXEC_SOCK", ""),
        b.client("true").env_remove("CLAUDE_HOST_EXEC_SOCK"),
    ] {
        let (code, _, err) = finished(disabled.output().unwrap());

        assert!(
            code == 125 && err.starts_with("host-run: host commands are disabled"),
            "{err}"
        );
    }
    let (code, _, err) = finished(
        b.client("true")
            .env("CLAUDE_HOST_EXEC_SOCK", b.path("missing.sock"))
            .output()
            .unwrap(),
    );

    assert!(
        code == 125 && err.starts_with("host-run: broker unreachable"),
        "{err}"
    );
}

#[test]
fn usage() {
    let status = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .output()
            .unwrap()
            .status
            .code()
    };

    assert_eq!(status(HOST_RUN, &[]), Some(2));
    assert_eq!(status(HOST_RUN, &["a", "b"]), Some(2));
    assert_eq!(status(HOST_EXEC, &["serve", "a"]), Some(2));
    assert_eq!(status(HOST_EXEC, &["run", "a"]), Some(2));

    let serve = |timeout: &'static str| {
        [
            "serve",
            "--zenity",
            "z",
            "--prompt-timeout",
            timeout,
            "--bash",
            "b",
            "--launcher",
            "l",
            "--config",
            "c",
            "--systemctl",
            "s",
            "sock",
            "unit",
            "root",
        ]
    };
    let full = serve("60");

    for args in [
        &[&full[..3], &full[5..]].concat()[..],
        &full[..15],
        &serve("soon"),
        &serve("0"),
        &[&full[..], &["--meta"]].concat(),
    ] {
        assert_eq!(status(HOST_EXEC, args), Some(2));
    }
}
