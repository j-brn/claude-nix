use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, process, thread};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};
use test_support::{Log, Served};

use crate::fixture::{
    Fixture, GENERATED, Launcher, TASK, TASK_STATUS, accepts, answered, launch, name_request,
    reply, root_entries, wait_child,
};

fn refusal(reason: &str) -> (i32, String, String) {
    (1, reply(&[], &[("", reason)]), String::new())
}

fn names_of(root: &Path, id: &str) -> Vec<String> {
    root_entries(root)
        .into_iter()
        .filter(|name| fs::read_link(root.join(name)).is_ok_and(|target| target == Path::new(id)))
        .collect()
}

#[test]
fn a_name_links_the_generated_id_and_labels_the_prompts_and_children() {
    let l = Launcher::generated(Fixture::new());
    let app = l.repo("app");
    let label = format!("\"alpha\" ({GENERATED})");

    assert_eq!(
        l.task_launch(&name_request("alpha")),
        (0, reply(&["alpha"], &[]), String::new())
    );
    assert_eq!(names_of(&l.fx.root, GENERATED), ["alpha"]);
    assert!(l.log.logged(&format!("{GENERATED} named name=\"alpha\"")));

    l.jail_appears(&app, "app");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (0, reply(&[&app], &[]), String::new())
    );

    let prompts = l.fx.zenity.prompts();

    assert!(
        prompts[0].starts_with(&format!(
            "Meta orchestrator {label} asks to start 1 child session.\n"
        )) && prompts[0].ends_with("claude-attach alpha &lt;slug&gt;."),
        "{}",
        prompts[0]
    );
    assert!(
        prompts[1].starts_with(&format!(
            "Start 1 child session of meta orchestrator {label}?\n"
        )),
        "{}",
        prompts[1]
    );

    let record: Value =
        serde_json::from_slice(&fs::read(l.fx.run.join(GENERATED).join("app.json")).unwrap())
            .unwrap();

    assert_eq!(
        (&record["task"], &record["name"]),
        (&json!(GENERATED), &json!("alpha"))
    );
    assert_eq!(l.tmux_calls()[0][6..8], ["-s", "app"]);
}

#[test]
fn a_name_taken_by_a_directory_or_a_symlink_is_refused() {
    let l = Launcher::generated(Fixture::new());
    let root = &l.fx.root;

    symlink(TASK, root.join("linked")).unwrap();
    symlink("nowhere", root.join("dangling")).unwrap();

    for name in [TASK, "linked", "dangling"] {
        assert_eq!(
            l.task_launch(&name_request(name)),
            refusal("name taken"),
            "{name}"
        );
    }
    assert!(fs::symlink_metadata(root.join(TASK)).unwrap().is_dir());
    assert_eq!(fs::read_link(root.join("linked")).unwrap(), Path::new(TASK));
    assert_eq!(
        fs::read_link(root.join("dangling")).unwrap(),
        Path::new("nowhere")
    );
    assert_eq!(names_of(root, GENERATED), Vec::<String>::new());
    assert_eq!(l.task_launch(&name_request("alpha")).0, 0);
}

#[test]
fn a_bad_name_or_request_is_refused_without_touching_the_root() {
    let l = Launcher::generated(Fixture::new());
    let before = root_entries(&l.fx.root);
    let long = "a".repeat(33);

    for name in [
        "task-alpha",
        "task-",
        GENERATED,
        "Alpha",
        "a/b",
        "../escape",
        "..",
        ".",
        "",
        "-a",
        "a\u{1b}",
        &long,
    ] {
        assert_eq!(
            l.task_launch(&name_request(name)),
            refusal("invalid name"),
            "{name}"
        );
    }

    for request in [
        r#"{"name":"alpha","x":1}"#,
        r#"{"name":"alpha","launch":[]}"#,
        r#"{"nam":"alpha"}"#,
    ] {
        assert_eq!(
            l.task_launch(request),
            refusal("malformed request"),
            "{request}"
        );
    }
    assert_eq!(root_entries(&l.fx.root), before);
    assert!(!l.fx.short.join("escape").exists());
}

#[test]
fn a_second_name_is_refused() {
    let l = Launcher::generated(Fixture::new());

    assert_eq!(l.task_launch(&name_request("alpha")).0, 0);

    for name in ["beta", "alpha"] {
        assert_eq!(
            l.task_launch(&name_request(name)),
            refusal("already named"),
            "{name}"
        );
    }
    assert_eq!(names_of(&l.fx.root, GENERATED), ["alpha"]);
}

#[test]
fn two_name_requests_at_once_create_one_symlink() {
    let l = &Launcher::generated(Fixture::new());
    let mut codes: Vec<i32> = thread::scope(|s| {
        let threads =
            ["alpha", "beta"].map(|name| s.spawn(move || l.task_launch(&name_request(name)).0));

        threads.map(|thread| thread.join().unwrap()).into()
    });

    codes.sort();
    assert_eq!(codes, [0, 1]);
    assert_eq!(names_of(&l.fx.root, GENERATED).len(), 1);
}

#[test]
fn a_restarted_launcher_keeps_its_name_and_sees_a_rename() {
    let mut l = Launcher::generated(Fixture::new());
    let app = l.repo("app");
    let request = launch(&[(&app, "brief-1.md")]);
    let denied = (1, reply(&[], &[(&app, "denied")]), String::new());

    assert_eq!(l.task_launch(&name_request("alpha")).0, 0);
    kill(Pid::from_raw(l.server.child.id() as i32), Signal::SIGTERM).unwrap();
    assert!(wait_child(&mut l.server.child).success());

    let mut server =
        l.fx.command(process::id(), GENERATED, std::slice::from_ref(&app))
            .spawn()
            .unwrap();
    let _log = Log::capture(&mut server);
    let _second = Served::new(server, [l.fx.base.clone(), l.fx.short.clone()]);

    assert!(accepts(&l.sock), "no second launcher");
    assert_eq!(
        l.task_launch(&name_request("beta")),
        refusal("already named")
    );

    l.fx.zenity.set("answer", "1");

    for name in ["alpha", "gamma"] {
        if name == "gamma" {
            fs::rename(l.fx.root.join("alpha"), l.fx.root.join("gamma")).unwrap();
        }

        assert_eq!(l.task_launch(&request), denied, "{name}");

        let prompt = l.fx.zenity.prompts().pop().unwrap();

        assert!(
            prompt.starts_with(&format!("Meta orchestrator \"{name}\" ({GENERATED}) asks")),
            "{prompt}"
        );
        assert_eq!(
            l.task_launch(&name_request("delta")),
            refusal("already named")
        );
        assert_eq!(names_of(&l.fx.root, GENERATED), [name]);
    }
}

#[test]
fn a_task_without_a_generated_id_cannot_be_named() {
    let l = Launcher::start();

    assert_eq!(
        l.task_launch(&name_request("alpha")),
        refusal("not a generated task id")
    );
    assert!(fs::symlink_metadata(l.fx.root.join("alpha")).is_err());
}

#[test]
fn the_status_reply_carries_the_name_once_it_is_registered() {
    let l = Launcher::generated(Fixture::new());
    let name = || {
        serde_json::from_str::<Value>(&l.exchange(b"{\"status\":{}}\n")).unwrap()["name"].clone()
    };

    assert_eq!(name(), Value::Null);
    assert_eq!(l.task_launch(&name_request("alpha")).0, 0);
    assert_eq!(name(), json!("alpha"));
}

/// Runs `task-status --title` as the meta session's hook, with the hook input `input`, the
/// socket `sock` and the task directory of `GENERATED`.
fn title_hook(sock: Option<&Path>, input: &str) -> (i32, String, String) {
    let mut command = Command::new(TASK_STATUS);

    command
        .arg("--title")
        .env("CLAUDE_TASK_DIR", format!("/home/u/root/{GENERATED}"))
        .env_remove("CLAUDE_TASK_SOCK")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(sock) = sock {
        command.env("CLAUDE_TASK_SOCK", sock);
    }

    let output = answered(&mut command, input).wait_with_output().unwrap();

    (
        output.status.code().unwrap(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

const QUIET: (i32, String, String) = (0, String::new(), String::new());

#[test]
fn the_title_hook_names_the_session_after_the_registration_unless_another_title_is_set() {
    let l = Launcher::generated(Fixture::new());
    let titled = (
        0,
        format!(
            "{{\"hookSpecificOutput\":{{\"hookEventName\":\"UserPromptSubmit\",\
             \"sessionTitle\":\"alpha ({GENERATED})\"}}}}\n"
        ),
        String::new(),
    );
    let own = json!({ "session_title": GENERATED }).to_string();

    assert_eq!(title_hook(Some(&l.sock), "{}"), QUIET);
    assert_eq!(l.task_launch(&name_request("alpha")).0, 0);

    for input in [r#"{"prompt":"hi"}"#, &own] {
        assert_eq!(title_hook(Some(&l.sock), input), titled, "{input}");
    }
    for input in [
        r#"{"session_title":"my own"}"#,
        "",
        "not json",
        r#"{"session_title":1}"#,
    ] {
        assert_eq!(title_hook(Some(&l.sock), input), QUIET, "{input}");
    }
    assert_eq!(title_hook(None, "{}"), QUIET);
    assert_eq!(title_hook(Some(&l.fx.short.join("none.sock")), "{}"), QUIET);
}

#[test]
fn the_title_hook_prints_nothing_for_a_bad_or_missing_reply() {
    let l = Launcher::generated(Fixture::new());
    let sock = l.fx.short.join("fake.sock");

    for reply in [
        "{\"status\":[],\"name\":\"Alpha\"}\n",
        "{\"status\":[],\"name\":\"alpha\"}",
    ] {
        let listener = UnixListener::bind(&sock).unwrap();
        let fake = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut request = String::new();

            BufReader::new(&conn).read_line(&mut request).unwrap();
            conn.write_all(reply.as_bytes()).unwrap();
            request
        });

        assert_eq!(title_hook(Some(&sock), "{}"), QUIET, "{reply}");
        assert_eq!(fake.join().unwrap(), "{\"status\":{}}\n");
        fs::remove_file(&sock).unwrap();
    }

    // A launcher that never answers holds the prompt for the socket timeout only.
    let listener = UnixListener::bind(&sock).unwrap();
    let started = Instant::now();

    assert_eq!(title_hook(Some(&sock), "{}"), QUIET);
    assert!(started.elapsed() < Duration::from_secs(5));

    // Another title and malformed input end the hook before it connects.
    listener.set_nonblocking(true).unwrap();
    while listener.accept().is_ok() {}

    for input in [r#"{"session_title":"my own"}"#, "not json"] {
        assert_eq!(title_hook(Some(&sock), input), QUIET, "{input}");
        assert!(listener.accept().is_err(), "{input}");
    }
}
