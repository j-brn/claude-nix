use std::fs::{DirBuilder, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::os::unix::net::UnixListener;
use std::process::Command;
use std::time::{Duration, SystemTime};
use std::{fs, thread};

use nix::fcntl::{Flock, FlockArg};
use nix::sys::signal::{Signal, kill};
use nix::sys::stat::Mode;
use nix::unistd::{Pid, mkfifo};
use serde_json::{Value, json};
use test_support::{WAIT, wait_until};

use crate::fixture::{
    Fixture, Launcher, TASK, TASK_LAUNCH, TASK_STATUS, call_log, hold_prompt, line, no_status,
    reply, text, wait_child,
};
use crate::nudge::backdate;

/// A status row whose `status.md` was usable, with its age taken out.
fn progress(mut row: Value) -> (Value, u64) {
    let age = row.as_object_mut().unwrap().remove("age").unwrap();

    (row, age.as_u64().unwrap())
}

#[test]
fn status_reports_a_child_that_waits_on_a_host_prompt() {
    let l = Launcher::start();
    let run = l.fx.run.join(TASK);

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&run)
        .unwrap();

    let lock = run.join("app.prompt.lock");
    let held = Flock::lock(
        File::create(&lock).unwrap(),
        FlockArg::LockExclusiveNonblock,
    )
    .unwrap();
    let mut waiting = no_status("app", "exited");

    waiting["prompt"] = json!(true);
    assert_eq!(l.status(), [waiting, no_status("lib_rs", "exited")]);

    let (code, stdout, _) = l.task_status();

    assert_eq!(
        (code, stdout.as_str()),
        (
            0,
            "app     exited  -  -  -  -  prompt\nlib_rs  exited  -  -  -  -\n"
        )
    );

    drop(held);
    assert_eq!(
        l.status(),
        [no_status("app", "exited"), no_status("lib_rs", "exited")]
    );

    // The probe must leave the lock free for the next prompt.
    assert!(Flock::lock(File::open(&lock).unwrap(), FlockArg::LockExclusiveNonblock).is_ok());
    assert!(!l.file("strip-calls").exists());
}

#[test]
fn client_without_a_launcher_exits_125() {
    for sock in ["", "/nonexistent/demo.sock"] {
        let output = Command::new(TASK_LAUNCH)
            .arg("{}")
            .env("CLAUDE_TASK_SOCK", sock)
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(125));
        assert!(output.stderr.starts_with(b"task-launch: "));

        let output = Command::new(TASK_STATUS)
            .env("CLAUDE_TASK_SOCK", sock)
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(125));
        assert!(output.stderr.starts_with(b"task-status: "));
    }
}

#[test]
fn status_lists_running_and_exited_children() {
    let l = Launcher::spawn(&["projects/app", "projects/lib.rs", "projects/spare"]);

    fs::write(l.file("live.app"), "").unwrap();
    l.write_status(
        "app",
        b"updated: 2026-12-11T10:00:00Z\n\
          setup | done | abc123\n\
          strip | working | -\n\
          style | waiting | -\n\
          last | parked | -\n",
    );
    l.write_status(
        "lib_rs",
        b"updated: 2026-12-11T10:00:00Z\n\
          a | done | abc123\n\
          b | parked | -\n\
          c | waiting | -\n",
    );

    let rows = l.status();

    assert_eq!(rows.len(), 3);

    let (app, app_age) = progress(rows[0].clone());
    let (lib, lib_age) = progress(rows[1].clone());

    assert_eq!(
        app,
        json!({"slug": "app", "session": "running", "prompt": false, "dialog": false, "package": "strip", "state": "working", "done": 1, "total": 4})
    );
    assert_eq!(
        lib,
        json!({"slug": "lib_rs", "session": "exited", "prompt": false, "dialog": false, "package": "b", "state": "parked", "done": 1, "total": 3})
    );
    assert!((100..1000).contains(&app_age) && (100..1000).contains(&lib_age));
    assert_eq!(rows[2], no_status("spare", "exited"));

    let sock = l.fx.run.join(TASK).join("tmux.sock").display().to_string();
    let call = |args: &[&str]| -> Vec<String> {
        ["-S", &sock]
            .iter()
            .chain(args)
            .map(|arg| arg.to_string())
            .collect()
    };
    // Only the running child's screen is looked at, for the dialog marker.
    let queried = [
        call(&["has-session", "-t", "=app"]),
        call(&[
            "display-message",
            "-p",
            "-t",
            "=app:",
            "#{?@claude-pane,#{@claude-pane},#{pane_id}}",
        ]),
        call(&["capture-pane", "-p", "-t", "%app"]),
        call(&["has-session", "-t", "=lib_rs"]),
        call(&["has-session", "-t", "=spare"]),
    ];

    assert_eq!(call_log(&l.file("session-calls")), queried);
    assert!(l.tmux_calls().is_empty());
    assert!(l.fx.zenity.prompts().is_empty());

    let (code, stdout, stderr) = l.task_status();
    let lines: Vec<&str> = stdout.lines().collect();
    let first: Vec<&str> = lines[0].split_whitespace().collect();

    assert_eq!((code, stderr.as_str(), lines.len()), (0, "", 3), "{stdout}");
    assert_eq!(first[..5], ["app", "running", "strip", "working", "1/4"]);
    assert!(
        first[5]
            .strip_suffix('s')
            .and_then(|age| age.parse::<u64>().ok())
            .is_some_and(|age| (100..1000).contains(&age)),
        "{stdout}"
    );
    assert_eq!(lines[1].split_whitespace().nth(4), Some("1/3"));
    assert_eq!(lines[2], "spare   exited   -      -        -    -");
}

// The screen clock runs on the launcher's monotonic clock, so this test waits it out once.
#[test]
fn a_still_child_is_busy_for_an_hour_after_its_agents_file_listed_running_work() {
    let l = Launcher::spawn(&["projects/app", "projects/lib.rs", "projects/spare"]);
    let agents = |session: &str| l.status_file(session).with_file_name("agents");
    let still = [
        "app",
        "app+ahead",
        "app+empty",
        "app+link",
        "app+old",
        "lib_rs",
        "spare",
    ];

    fs::write(
        l.fx.root.join(format!("{TASK}.state/used")),
        "app+ahead/brief-1.md\napp+empty/brief-1.md\napp+link/brief-1.md\napp+old/brief-1.md\n",
    )
    .unwrap();
    for session in still {
        l.write_status(session, b"build | working | -\n");
        fs::write(agents(session), "shell | nix build\n").unwrap();
        fs::write(l.file(&format!("live.{session}")), "").unwrap();
    }
    fs::remove_file(l.status_file("spare")).unwrap();
    fs::write(agents("app+empty"), "").unwrap();
    fs::remove_file(agents("app+link")).unwrap();
    symlink(agents("app"), agents("app+link")).unwrap();
    l.write_status("lib_rs", b"build | waiting | -\n");

    // The first look only starts the screen clocks.
    assert!(
        l.status()
            .iter()
            .all(|row| row["dialog"] == json!(false) && row.get("busy").is_none())
    );
    thread::sleep(Duration::from_secs(21));

    backdate(&agents("app"), 3570);
    backdate(&agents("app+old"), 3600);
    File::options()
        .write(true)
        .open(agents("app+ahead"))
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(3600))
        .unwrap();

    let rows = l.status();
    let row = |session: &str| rows.iter().find(|row| row["slug"] == session).unwrap();

    assert_eq!(rows.len(), still.len());
    assert_eq!(row("app")["dialog"], json!(false));
    assert!((3570..3600).contains(&row("app")["busy"].as_u64().unwrap()));
    assert_eq!(row("app+ahead")["busy"], json!(0));
    for session in ["app+empty", "app+link", "app+old", "spare"] {
        assert_eq!(row(session)["dialog"], json!(true), "{session}");
        assert_eq!(row(session).get("busy"), None, "{session}");
    }
    assert_eq!(row("lib_rs")["dialog"], json!(false));
    assert_eq!(row("lib_rs").get("busy"), None);

    let (code, stdout, _) = l.task_status();
    let last = |session: &str| {
        stdout
            .lines()
            .find(|line| line.split_whitespace().next() == Some(session))
            .and_then(|line| line.rsplit("  ").next())
            .unwrap()
    };

    assert_eq!(code, 0);
    assert_eq!(last("app"), "busy 59m", "{stdout}");
    assert_eq!(last("app+ahead"), "busy 0m", "{stdout}");
    assert_eq!(last("app+old"), "dialog?", "{stdout}");

    // A host prompt and an ended session show as such, whatever the file lists.
    fs::create_dir_all(l.fx.run.join(TASK)).unwrap();
    let _held = hold_prompt(&l, "app");
    fs::remove_file(l.file("live.app+ahead")).unwrap();

    let rows = l.status();

    assert_eq!(rows[0]["prompt"], json!(true));
    assert!(rows[0].get("busy").is_none());
    assert_eq!(rows[1]["session"], "exited");
    assert!(rows[1].get("busy").is_none());
}

#[test]
fn an_open_view_or_the_agents_screen_shows_at_the_first_look() {
    let l = Launcher::start();
    let view = l.status_file("app").with_file_name("view");
    let shown = || {
        let (code, stdout, _) = l.task_status();

        assert_eq!(code, 0);
        stdout.lines().next().unwrap().to_owned()
    };

    l.write_status("app", b"build | working | -\n");
    fs::write(l.file("live.app"), "").unwrap();
    for closed in ["main", "agents", "agent\n", ""] {
        fs::write(&view, closed).unwrap();
        assert_eq!(l.status()[0].get("view"), None, "{closed:?}");
    }

    fs::write(&view, "agent").unwrap();
    assert_eq!(l.status()[0]["view"], json!(true));
    assert!(shown().ends_with("s  view"), "{}", shown());

    fs::write(&view, "main").unwrap();
    fs::write(
        l.file("screen.app"),
        "❯ describe a task for a new session\n",
    )
    .unwrap();
    assert_eq!(l.status()[0]["view"], json!(true));

    // A host prompt and an ended session show as such, whatever the file says.
    fs::write(&view, "agent").unwrap();
    fs::create_dir_all(l.fx.run.join(TASK)).unwrap();

    let held = hold_prompt(&l, "app");

    assert_eq!(l.status()[0].get("view"), None);
    assert!(shown().ends_with("  prompt"), "{}", shown());
    drop(held);
    fs::remove_file(l.file("live.app")).unwrap();
    assert_eq!(l.status()[0].get("view"), None);
}

#[test]
fn a_symlinked_status_file_gives_no_package_data() {
    let l = Launcher::start();
    let real = l.file("real-status.md");

    fs::write(&real, "updated: x\na | working | -\n").unwrap();
    symlink(&real, l.status_file("app")).unwrap();

    assert_eq!(l.status()[0], no_status("app", "exited"));
}

#[test]
fn a_fifo_status_file_gives_no_package_data_without_blocking() {
    let l = Launcher::start();

    mkfifo(&l.status_file("app"), Mode::S_IRWXU).unwrap();

    assert_eq!(l.status()[0], no_status("app", "exited"));
}

#[test]
fn a_status_file_is_read_up_to_8_kib_without_the_cut_line() {
    let l = Launcher::start();
    let mut text = b"updated: 2026-12-11T00:00:00Z\n".to_vec();

    // Lines of 256 bytes after a 30-byte header: the cap falls inside p31.
    for i in 0..40 {
        let state = if i == 31 { "working" } else { "done" };
        let line = format!("p{i:02} | {state} | ");

        text.extend(format!("{line}{}\n", "c".repeat(255 - line.len())).bytes());
    }
    l.write_status("app", &text);

    let (row, _) = progress(l.status()[0].clone());

    assert_eq!(
        row,
        json!({"slug": "app", "session": "exited", "prompt": false, "dialog": false, "package": null, "state": null, "done": 31, "total": 31})
    );
}

#[test]
fn a_status_file_of_exactly_8_kib_keeps_its_last_line() {
    let l = Launcher::start();
    let mut text = b"updated: 2026-12-11T00:00:00Z\n".to_vec();

    for i in 0..31 {
        let line = format!("p{i:02} | done | ");

        text.extend(format!("{line}{}\n", "c".repeat(255 - line.len())).bytes());
    }
    text.extend(b"last | done | ");
    text.resize(8192, b'c');
    l.write_status("app", &text);

    let (row, _) = progress(l.status()[0].clone());

    assert_eq!(row["total"], 32);
}

#[test]
fn a_status_request_with_extra_fields_is_refused_as_malformed() {
    let l = Launcher::start();

    assert_eq!(
        l.exchange(b"{\"status\":{\"x\":1}}\n"),
        reply(&[], &[("", "malformed request")])
    );
    assert!(l.log.logged(
        "demo invalid reason=\"malformed request\" request=\"{\\\"status\\\":{\\\"x\\\":1}}\\n\""
    ));
}

#[test]
fn a_status_file_is_read_up_to_64_lines() {
    let l = Launcher::start();
    let mut text = String::from("updated: x\n");

    for i in 0..63 {
        text.push_str(&format!("p{i} | done | -\n"));
    }
    text.push_str("late | working | -\n");
    l.write_status("app", text.as_bytes());

    let (row, _) = progress(l.status()[0].clone());

    assert_eq!(
        row,
        json!({"slug": "app", "session": "exited", "prompt": false, "dialog": false, "package": null, "state": null, "done": 63, "total": 63})
    );
}

#[test]
fn escape_bytes_in_a_status_file_never_leave_the_launcher() {
    let l = Launcher::start();

    l.write_status(
        "app",
        b"updated: \x1b[2J\n\
          \x1b[2Jevil | working | -\n\
          name\xff | working | -\n\
          fine\x1b | working | -\n\
          ok | waiting | \x1b]0;title\x07\n\
          set | working\x1b[0m | -\n",
    );

    let (row, _) = progress(l.status()[0].clone());

    assert_eq!(
        row,
        json!({"slug": "app", "session": "exited", "prompt": false, "dialog": false, "package": "ok", "state": "waiting", "done": 0, "total": 1})
    );

    let (code, stdout, _) = l.task_status();

    assert_eq!(code, 0);
    assert!(
        stdout
            .bytes()
            .all(|b| b == b'\n' || (b' '..=b'~').contains(&b))
    );
}

#[test]
fn bad_status_lines_are_skipped() {
    let l = Launcher::start();
    let long = "a".repeat(33);

    l.write_status(
        "app",
        format!(
            "updated: x\n\
             \n\
             | done | -\n\
             -dash | done | -\n\
             .dot | done | -\n\
             {long} | done | -\n\
             a b | done | -\n\
             a | finished | -\n\
             a | Done | -\n\
             a | done\n\
             a | done | - | extra\n\
             a,b | done | -\n\
             good | done | abc\n\
             also | waiting | -\n"
        )
        .as_bytes(),
    );

    let (row, _) = progress(l.status()[0].clone());

    assert_eq!(
        row,
        json!({"slug": "app", "session": "exited", "prompt": false, "dialog": false, "package": "also", "state": "waiting", "done": 1, "total": 2})
    );
}

#[test]
fn status_is_answered_while_a_launch_prompt_is_open() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = line(&[(&app, "brief-1.md")]);

    l.fx.zenity.hold_prompt();
    l.fx.zenity.set("answer", "1");

    thread::scope(|s| {
        let first = s.spawn(|| l.exchange(&request));

        assert!(l.fx.zenity.entered());
        assert_eq!(
            l.status(),
            [no_status("app", "exited"), no_status("lib_rs", "exited")]
        );
        assert_eq!(l.exchange(&request), reply(&[], &[("", "busy")]));
        l.fx.zenity.set("release", "");
        assert_eq!(first.join().unwrap(), reply(&[], &[(&app, "denied")]));
    });

    assert!(l.log.lines().iter().all(|line| !line.contains("status")));
}

#[test]
fn task_status_exits_1_on_a_refusal() {
    let fx = Fixture::new();
    let sock = fx.short.join("fake.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let refusal =
        "{\"started\":[],\"refused\":[{\"repo\":\"\",\"reason\":\"too many connections\"}]}\n";

    listener.set_nonblocking(true).unwrap();

    thread::scope(|s| {
        s.spawn(|| {
            let mut accepted = None;

            assert!(wait_until(
                || {
                    accepted = listener.accept().ok();
                    accepted.is_some()
                },
                WAIT
            ));

            let (mut conn, _) = accepted.unwrap();
            let mut request = String::new();

            BufReader::new(&conn).read_line(&mut request).unwrap();
            assert_eq!(request, "{\"status\":{}}\n");
            conn.write_all(refusal.as_bytes()).unwrap();
        });

        let output = Command::new(TASK_STATUS)
            .env("CLAUDE_TASK_SOCK", &sock)
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(text(&output.stderr), format!("task-status: {refusal}"));
    });

    let _ = fs::remove_dir_all(&fx.short);
    let _ = fs::remove_dir_all(&fx.base);
}

#[test]
fn shutdown_removes_the_socket() {
    let mut l = Launcher::start();

    kill(Pid::from_raw(l.server.child.id() as i32), Signal::SIGTERM).unwrap();

    assert!(wait_child(&mut l.server.child).success());
    assert!(!l.sock.exists());
    assert!(l.fx.root.join(format!("{TASK}.state/lock")).exists());
}
