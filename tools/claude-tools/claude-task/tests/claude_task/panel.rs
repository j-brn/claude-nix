use std::fs::{DirBuilder, File};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant, SystemTime};
use std::{fs, thread};

use nix::sys::stat::Mode;
use nix::unistd::mkfifo;
use serde_json::Value;
use test_support::{WAIT, wait_until};

use crate::fixture::{
    CLAUDE_TASK, GENERATED, Home, Launcher, TASK, answered, hold_prompt, text, tmux_calls,
    wait_child,
};

/// The status reply with `app` running and its other two sessions exited.
fn status_reply(age: &Value) -> String {
    let exited = |slug: &str| {
        format!(
            "{{\"slug\":\"{slug}\",\"session\":\"exited\",\"prompt\":false,\"dialog\":false,\
             \"package\":null,\"state\":null,\"done\":null,\"total\":null,\"age\":null}}"
        )
    };

    format!(
        "{{\"status\":[{{\"slug\":\"app\",\"session\":\"running\",\"prompt\":true,\
         \"dialog\":false,\"package\":\"A-2\",\"state\":\"working\",\"done\":1,\"total\":3,\
         \"age\":{age}}},{},{}],\"name\":null}}\n",
        exited("app+api"),
        exited("lib_rs")
    )
}

#[test]
fn the_panel_draws_every_session_with_its_packages_agents_and_decisions() {
    let l = Launcher::meta(&["projects/app", "projects/lib.rs"]);
    let app = l.out("app");
    // A held host prompt keeps the state word off the screen clock of `dialog?`.
    let _held = hold_prompt(&l, "app");

    fs::write(
        l.fx.root.join(format!("{TASK}.state/used")),
        "app/brief-1.md\napp+api/brief-1.md\n",
    )
    .unwrap();
    l.write_status(
        "app",
        b"A-1 | done | abc\nA-2 | working | -\nA-3 | waiting | -\n",
    );
    fs::write(l.file("live.app"), "").unwrap();
    fs::write(format!("{app}/agents"), "editor | preset tests\n").unwrap();
    fs::write(l.task_file("agents"), "scout | Locate strip code\n").unwrap();
    for name in [
        "decision-3.md",
        "decision-4.md",
        "decision-12345.md",
        "decision-x.md",
        "decision-7.txt",
        "answer-4.md",
    ] {
        fs::write(format!("{app}/{name}"), "\x1b[2J text never read\n").unwrap();
    }
    fs::create_dir(l.task_file("repos/app/in")).unwrap();
    fs::write(l.task_file("repos/app/in/answer-3.md"), "").unwrap();

    // Without `packages` the panel lists the packages of the `status.md` files, untitled.
    let untitled = "Hv||||meta\nAc|scout|Locate strip code\nSc\n\
                    H-|prompt|1|3|app\nP-|done|A-1|\nP-|working|A-2|\nAc|editor|preset tests\n\
                    P-|waiting|A-3|\nDl|4\nS-\n\
                    H-|exited|||app+api\nS-\n\
                    H-|not launched|||lib_rs\n";

    assert!(l.shows_panel(untitled), "{}", l.panel());

    fs::write(
        l.task_file("packages"),
        "app | A-1 | First title\napp | A-2 | Second\napp | A-4 | Later\n\
         app+docs | D-1 | Docs\n",
    )
    .unwrap();

    let titled = "Hv||||meta\nAc|scout|Locate strip code\nSc\n\
                  H-|prompt|1|3|app\nP-|done|A-1|First title\nP-|working|A-2|Second\n\
                  Ac|editor|preset tests\nP-|planned|A-4|Later\nP-|waiting|A-3|\nDl|4\nS-\n\
                  H-|exited|||app+api\nS-\n\
                  H-|not launched|||lib_rs\nS-\n\
                  H-|not launched|||app+docs\nPl|planned|D-1|Docs\n";

    assert!(l.shows_panel(titled), "{}", l.panel());

    // The status reply carries none of the panel's data and keeps its fields.
    let reply = l.exchange(b"{\"status\":{}}\n");
    let age = serde_json::from_str::<Value>(&reply).unwrap()["status"][0]["age"].clone();
    assert_eq!(reply, status_reply(&age));

    // A panel pane of 8 rows, beside a host shell, keeps one for its hint, folds the done packages and cuts the rest.
    fs::write(l.file("panes"), "0 0 40 100\n0 0 30 120\n0 1 8 150\n").unwrap();
    assert!(
        l.shows_panel(
            "Hv||||meta\nAc|scout|Locate strip code\nSc\nH-|prompt|1|3|app\n\
             P-|done||done: A-1\nP-|working|A-2|Second\nCl\n"
        ),
        "{}",
        l.panel()
    );

    // The view of a session marks it, and an exited session's agents are not shown.
    fs::write(l.file("panes"), "0 0 40 100\n1 0 40 200\n").unwrap();
    fs::write(l.file("clients"), "200 app\n").unwrap();
    fs::remove_file(l.file("live.app")).unwrap();
    assert!(
        l.shows_panel(
            &titled
                .replace("Hv||||meta", "H-||||meta")
                .replace("H-|prompt|1|3|app", "Hv|prompt|1|3|app")
                .replace("Ac|editor|preset tests\n", "")
        ),
        "{}",
        l.panel()
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "each stage overwrites or replaces the files the one before left for the same live panel"
)]
fn the_panel_shows_no_unfiltered_byte_of_session_files() {
    let l = Launcher::meta(&["projects/app"]);
    let status = l.status_file("app");
    let _held = hold_prompt(&l, "app");
    let agents = PathBuf::from(format!("{}/agents", l.out("app")));
    let packages = l.task_file("packages");
    let elsewhere = l.file("elsewhere");

    fs::write(
        l.fx.root.join(format!("{TASK}.state/used")),
        "app/brief-1.md\n",
    )
    .unwrap();
    fs::write(l.file("live.app"), "").unwrap();
    l.write_status(
        "app",
        b"#[fg=red]x | working | -\nA-1 | done | -\n\x1b[2J | waiting | -\nA-2 | working | \x1b[2J\n",
    );
    fs::write(
        &packages,
        [
            &b"app | A-1 | \x1b]0;title\x07Gateway | wire #[fg=red] \r\n"[..],
            b"app+ | B-1 | bad session\n",
            b"../app | B-2 | bad session\n",
            b"a\x1bp | B-3 | bad session\n",
            b"app | -x | bad package\n",
            b"app | B 4 | bad package\n",
            b"app | B#5 | bad package\n",
            b"app | B-6\n",
            b"app | A-3 | \xff\xfe",
            "x".repeat(60).as_bytes(),
            b"\n",
        ]
        .concat(),
    )
    .unwrap();
    fs::write(
        &agents,
        "editor | \x1b[31mred\x1b[0m #{pane_title} | pipe\n#x | bad type\nty pe | bad\n\
         a\x1b | bad\n-x | bad\nreviewer:main | ok\n",
    )
    .unwrap();

    let header = "Hv||||meta\nSc\nH-|prompt|1|2|app\n";
    let hostile = format!(
        "{header}P-|done|A-1|?]0;title?Gateway | wire #[fg=red]\n\
         P-|planned|A-3|??{}\nPl|working|A-2|\nA-|editor|?[31mred?[0m #{{pane_title}} | pipe\n\
         A-|reviewer:main|ok\n",
        "x".repeat(38)
    );

    assert!(l.shows_panel(&hostile), "{}", l.panel());

    // Lines past 256 and bytes past 8192 are not read.
    let many: String = (1..=300).map(|n| format!("app | P-{n} | t\n")).collect();

    fs::write(&packages, &many).unwrap();
    assert!(
        wait_until(|| l.panel().contains("P-|planned|P-256|t\n"), WAIT),
        "{}",
        l.panel()
    );
    assert!(!l.panel().contains("P-257"));

    let agent_lines: String = (1..=70).map(|n| format!("editor | job {n}\n")).collect();

    fs::write(&agents, agent_lines).unwrap();
    fs::write(
        &packages,
        format!("app | A-1 | {}\napp | A-3 | late\n", "x".repeat(8170)),
    )
    .unwrap();
    assert!(
        l.shows_panel(&format!(
            "{header}P-|done|A-1|{}\nPl|working|A-2|\nA-|editor|job 1\nA-|editor|job 2\n\
             A-|editor|job 3\nA-|editor|job 4\nA-|editor|job 5\nA-|editor|job 6\nA-|58\n",
            "x".repeat(40)
        )),
        "{}",
        l.panel()
    );

    let pad = "x".repeat(8180);

    fs::write(&agents, format!("editor | first\n{pad}\neditor | late\n")).unwrap();
    l.write_status(
        "app",
        format!("A-1 | done | -\n{pad}\nA-2 | working | -\n").as_bytes(),
    );
    assert!(
        l.shows_panel(&format!(
            "Hv||||meta\nSc\nH-|prompt|1|1|app\nAc|editor|first\nPl|done|A-1|{}\n",
            "x".repeat(40)
        )),
        "{}",
        l.panel()
    );

    // A symlink or a FIFO in place of a file reads as missing and does not stall the draw.
    fs::write(
        &elsewhere,
        "app | A-1 | linked\nA-1 | done | -\neditor | linked\n",
    )
    .unwrap();
    for path in [&packages, &agents, &status] {
        fs::remove_file(path).unwrap();
        symlink(&elsewhere, path).unwrap();
    }

    let missing = "Hv||||meta\nSc\nH-|prompt|||app\n";

    assert!(l.shows_panel(missing), "{}", l.panel());

    for path in [&packages, &agents, &status] {
        fs::remove_file(path).unwrap();
        mkfifo(path, Mode::from_bits_truncate(0o600)).unwrap();
    }
    fs::write(l.task_file("agents"), "scout | after the FIFOs\n").unwrap();
    assert!(
        l.shows_panel("Hv||||meta\nAc|scout|after the FIFOs\nSc\nH-|prompt|||app\n"),
        "{}",
        l.panel()
    );
}

#[test]
fn the_panel_reads_decisions_from_a_bounded_scan_of_real_directories() {
    let l = Launcher::meta(&["projects/app", "projects/lib.rs"]);
    let app = l.out("app");
    let lib = l.out("lib_rs");
    let answers = l.fx.root.join("answers");

    // Decisions and answers are created in opposite orders, so a scan of the first 512
    // entries of each never sees every answer to the decisions it found.
    fs::create_dir_all(&app).unwrap();
    fs::create_dir(l.task_file("repos/app/in")).unwrap();
    for n in 0..1000 {
        fs::write(format!("{app}/decision-{n}.md"), "").unwrap();
        fs::write(
            l.task_file(&format!("repos/app/in/answer-{}.md", 999 - n)),
            "",
        )
        .unwrap();
    }

    fs::create_dir_all(&lib).unwrap();
    fs::create_dir(&answers).unwrap();
    for name in ["decision-04.md", "decision-5.md", "decision-0012.md"] {
        fs::write(format!("{lib}/{name}"), "").unwrap();
    }
    for name in ["answer-4.md", "answer-12.md"] {
        fs::write(answers.join(name), "").unwrap();
    }
    symlink(&answers, l.task_file("repos/lib_rs/in")).unwrap();

    assert!(
        wait_until(
            || l.panel()
                .ends_with("H-|not launched|||lib_rs\nD-|4\nD-|5\nDl|12\n"),
            WAIT
        ),
        "{}",
        l.panel()
    );

    let panel = l.panel();
    let (app_lines, _) = panel.split_once("H-|not launched|||lib_rs\n").unwrap();

    assert!(
        app_lines.starts_with("Hv||||meta\nSc\nH-|not launched|||app\n"),
        "{panel}"
    );
    assert_eq!(
        app_lines
            .lines()
            .filter(|line| line.starts_with('D'))
            .count(),
        8,
        "{panel}"
    );

    fs::remove_file(l.task_file("repos/lib_rs/in")).unwrap();
    fs::rename(&answers, l.task_file("repos/lib_rs/in")).unwrap();
    assert!(
        wait_until(
            || l.panel().ends_with("H-|not launched|||lib_rs\nDl|5\n"),
            WAIT
        ),
        "{}",
        l.panel()
    );
}

#[test]
fn start_opens_the_panel_beside_the_claude_pane_only_in_a_wide_terminal() {
    let fx = Home::new();
    let exe = fs::canonicalize(CLAUDE_TASK).unwrap().display().to_string();
    let tmux = fx.base.join("tmux").display().to_string();
    let calls = |width: Option<&str>| {
        let _ = fs::remove_file(fx.file("tmux-calls"));
        let _ = fs::remove_file(fx.file("display"));
        let _ = fs::remove_file(fx.file("task-set"));

        if let Some(width) = width {
            fs::write(fx.file("display"), width).unwrap();
        }

        let mut command = fx.start_command(&[GENERATED]);

        command
            .env("CLAUDE_JAIL_TMUX", "1")
            .env("TMUX", "/run/claude-tmux/1.sock,1,0")
            .env("TMUX_PANE", "%7");

        let output = answered(&mut command, "y\n").wait_with_output().unwrap();

        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(text(&output.stderr), "", "{width:?}");
        tmux_calls(&fx.short)
    };
    let width = ["display-message", "-p", "-t", "%7", "#{window_width}"].map(String::from);

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(fx.root().join(GENERATED))
        .unwrap();

    // -d leaves the Claude pane active, so it keeps the keys. tmux rounds the resize hook's 30%
    // down, so the widths match it; the hook acts only once @task is set, after the split.
    for (columns, size) in [
        ("120\n", "36"),
        ("121\n", "36"),
        ("199\n", "59"),
        ("201\n", "60"),
    ] {
        assert_eq!(
            calls(Some(columns)),
            [
                width.to_vec(),
                [
                    "split-window",
                    "-h",
                    "-f",
                    "-d",
                    "-l",
                    size,
                    "-t",
                    "%7",
                    "--",
                    &exe,
                    "panel",
                    "--tmux",
                    &tmux,
                    GENERATED,
                    ";",
                    "select-pane",
                    "-d",
                    "-t",
                    ":0.{right}",
                    ";",
                    "set-option",
                    "-F",
                    "-t",
                    ":0.{right}",
                    "@panel",
                    "#{pane_id}",
                ]
                .map(String::from)
                .to_vec(),
            ]
        );
        assert_eq!(fx.read("split-task-set"), "no\n", "{columns:?}");
    }

    for narrow in [Some("119\n"), Some("wide\n"), None] {
        assert_eq!(calls(narrow), [width.to_vec()], "{narrow:?}");
    }
}

fn panel(fx: &Home) -> Child {
    fx.command("panel")
        .arg("--tmux")
        .arg(fx.base.join("tmux"))
        .arg(GENERATED)
        .env("TMUX_PANE", "%9")
        .stdout(File::create(fx.file("panel-out")).unwrap())
        .spawn()
        .unwrap()
}

fn panel_file(fx: &Home) -> PathBuf {
    let dir = fx.run.join("claude-task").join(GENERATED);

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    dir.join("panel")
}

fn shows(fx: &Home, screen: &str) -> bool {
    wait_until(
        || fs::read_to_string(fx.file("panel-out")).is_ok_and(|out| out.ends_with(screen)),
        WAIT,
    )
}

fn still_runs(child: &mut Child) -> bool {
    thread::sleep(Duration::from_millis(1500));
    child.try_wait().unwrap().is_none()
}

#[test]
fn panel_cuts_its_file_to_the_pane_and_ends_when_the_session_does_not_name_it() {
    let fx = Home::new();

    fx.task(GENERATED);

    let _launcher = fx.launcher(GENERATED);

    fs::write(
        panel_file(&fx),
        b"N-|abcdefghijkl\nN-|x\x1b[31my\xc3\xa9z\tq\r\nN-|third\nN-|fourth\n",
    )
    .unwrap();
    fs::write(fx.file("display"), "1 12 3\n").unwrap();

    let mut child = panel(&fx);
    let screen = "\x1b[H\x1b[J  \x1b[2mabcdefghij\x1b[0m\r\n  \x1b[2mx[31myzq\x1b[0m\r\n\
                  \x1b[2mF10 hide · \x1b[0m…\x1b[0m";
    let start = format!("\x1b[?1049h{screen}");
    let moved = |out: &str| {
        out.strip_prefix(&start)
            .and_then(|rest| rest.strip_prefix("\x1b[H\x1b[J  \x1b[2m"))
            .is_some_and(|row| !row.is_empty() && !row.starts_with("abcdefghij"))
    };

    assert!(shows(&fx, screen));
    assert!(still_runs(&mut child));
    // The long first row starts to move after two seconds.
    assert!(wait_until(
        || fs::read_to_string(fx.file("panel-out")).is_ok_and(|out| moved(&out)),
        WAIT
    ));
    assert!(tmux_calls(&fx.short).iter().all(|call| call
        == &[
            "display-message",
            "-p",
            "-t",
            "%9",
            "#{==:#{pane_id},#{@panel}} #{pane_width} #{pane_height}"
        ]));
    // The session names no panel or another one.
    fs::write(fx.file("display"), "0 6 3\n").unwrap();
    assert!(wait_child(&mut child).success());

    let out = fx.read("panel-out");

    assert!(out.starts_with(&start), "{out:?}");
    assert!(moved(&out), "{out:?}");
    assert!(out.ends_with("\x1b[?1049l"), "{out:?}");
}

#[test]
fn panel_survives_a_missing_file_and_marks_a_stale_one() {
    let fx = Home::new();

    fx.task(GENERATED);

    let _launcher = fx.launcher(GENERATED);
    let file = panel_file(&fx);

    fs::remove_dir(file.parent().unwrap()).unwrap();
    fs::write(fx.file("display"), "1 10 4\n").unwrap();

    let mut child = panel(&fx);
    let hint = "\x1b[2mF10 hide \x1b[0m…\x1b[0m";

    assert!(shows(
        &fx,
        &format!("\x1b[?1049h\x1b[H\x1b[J\x1b[0m\r\n\x1b[0m\r\n\x1b[0m\r\n{hint}")
    ));
    assert!(still_runs(&mut child));

    let file = panel_file(&fx);
    let tmp = file.with_file_name(".panel");
    let written = Instant::now();

    fs::write(&tmp, "N-|one\nN-|two\nN-|three\nN-|four\n").unwrap();
    File::options()
        .write(true)
        .open(&tmp)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(11))
        .unwrap();
    fs::rename(&tmp, &file).unwrap();
    assert!(shows(
        &fx,
        &format!(
            "\x1b[H\x1b[J  \x1b[2mone\x1b[0m\r\n  \x1b[2mtwo\x1b[0m\r\n\x1b[33mstale\x1b[0m\r\n{hint}"
        )
    ));
    // After 10 seconds a file that was new when it was written is stale too.
    assert!(written.elapsed() < Duration::from_secs(10));

    fs::write(&file, "N-|fresh\n").unwrap();
    assert!(shows(
        &fx,
        &format!("\x1b[H\x1b[J  \x1b[2mfresh\x1b[0m\r\n\x1b[0m\r\n\x1b[0m\r\n{hint}")
    ));
    assert!(still_runs(&mut child));

    // A failed size query means the pane or the meta session's tmux server is gone.
    fs::remove_file(fx.file("display")).unwrap();
    assert!(wait_child(&mut child).success());
    assert!(fx.read("panel-out").ends_with("\x1b[?1049l"));
}

#[test]
fn panel_ends_when_the_launcher_that_wrote_its_file_is_gone() {
    let fx = Home::new();
    let file = panel_file(&fx);

    fx.task(GENERATED);
    fs::write(&file, "N-|earlier launcher\n").unwrap();
    fs::write(fx.file("display"), "1 20 1\n").unwrap();

    let started = Instant::now();

    // The start opens the panel before its launcher takes the lock, so until its run time
    // reaches the probe delay a free lock does not end it while its file is unchanged.
    let mut child = panel(&fx);

    assert!(shows(&fx, "\x1b[H\x1b[J  \x1b[2mearlier launcher\x1b[0m"));
    assert!(still_runs(&mut child));

    let launcher = fx.launcher(GENERATED);

    fs::write(&file, "N-|this launcher\n").unwrap();
    assert!(shows(&fx, "\x1b[H\x1b[J  \x1b[2mthis launcher\x1b[0m"));
    assert!(still_runs(&mut child));

    drop(launcher);
    assert!(wait_child(&mut child).success());
    // From 20 seconds on a free lock ends the panel even if its file never changed.
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(fx.read("panel-out").ends_with("\x1b[?1049l"));
}
