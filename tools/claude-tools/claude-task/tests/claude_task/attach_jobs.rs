//! The jobs in the list of `attach`, and their logs on a terminal.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use test_support::{WAIT, wait_until};

use crate::attach_terminal::Terminal;
use crate::fixture::{Home, add_job, set_job_state, text, wait_child};

const RUNNING: &str = "active running 0 0";
const CTRL_C: &[u8] = b"\x03";

fn id(age: u64, pid: u32) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    format!("{}-{pid}", now - age)
}

/// An ordinary session in the project `app`.
fn session(fx: &Home) {
    let dir = fx.run.join("claude-tmux");

    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("41.sock"), "").unwrap();
    fs::write(
        dir.join("41.sock.sessions"),
        "S 41 $0 0 %1  0 app\nP $0 %1 0 Fix it\n",
    )
    .unwrap();
}

fn listed(fx: &Home, words: &[&str]) -> (Option<i32>, String, String) {
    let output = fx
        .command("attach")
        .arg(fx.file("config.json"))
        .args(words)
        .output()
        .unwrap();

    (
        output.status.code(),
        text(&output.stdout).into(),
        text(&output.stderr).into(),
    )
}

fn append(log: &Path, bytes: &[u8]) {
    File::options()
        .append(true)
        .open(log)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

#[test]
fn jobs_stand_after_the_sessions_and_a_word_finds_them() {
    let fx = Home::new();

    session(&fx);
    assert_eq!(listed(&fx, &[]).1, "1 app  idle  detached\n» Fix it\n");
    assert!(!fx.file("states-argv").exists());

    let (train, tune, gone) = (id(7300, 5), id(200, 6), id(500_000, 7));
    let eval = id(100, 8);

    add_job(&fx.home, &train, "train", "/c/app", true);
    add_job(&fx.home, &tune, "tune", "/c/lib.rs", false);
    add_job(&fx.home, &gone, "train", "/c/app", false);
    set_job_state(&fx.short, &train, RUNNING);
    set_job_state(&fx.short, &tune, "deactivating stop-sigterm 0 0");

    let list = |train: &str, tune: &str| {
        format!(
            "1 app  idle  detached\n» Fix it\n\
             2 lib.rs  job tune  {tune}\n\
             3 app  job train  {train}  GPU\n\
             4 app  job train  unknown  5d\n"
        )
    };

    assert_eq!(
        listed(&fx, &[]),
        (Some(0), list("running  2h", "stopping  3m"), String::new())
    );
    assert_eq!(fx.read("states-argv").lines().count(), 1);
    assert_eq!(listed(&fx, &["tu"]).1, "1 lib.rs  job tune  stopping  3m\n");
    assert_eq!(listed(&fx, &["lib.rs"]).1, listed(&fx, &["tu"]).1);
    assert_eq!(
        listed(&fx, &["app"]).1,
        "1 app  idle  detached\n» Fix it\n\
         2 app  job train  running  2h  GPU\n\
         3 app  job train  unknown  5d\n"
    );
    assert_eq!(
        listed(&fx, &["nothing"]),
        (
            Some(1),
            String::new(),
            "claude-task: no running session and no job matches \"nothing\"\n".into()
        )
    );

    // Under the name a session there has.
    let worktree = fx.home.join("c/app/.claude/worktrees/b");

    fs::create_dir_all(fx.home.join("c/app/.git")).unwrap();
    add_job(&fx.home, &eval, "eval", worktree.to_str().unwrap(), false);
    assert!(
        listed(&fx, &["app/b"])
            .1
            .starts_with("1 app/b  job eval  unknown  ")
    );
    fs::remove_dir_all(host_service::job::dir(&fx.home, &eval)).unwrap();

    fs::write(fx.file("states-fail"), "").unwrap();

    // Without an answer a job counts up to its last output, which was at its start here.
    let unanswered = listed(&fx, &[]).1;

    assert!(
        unanswered.starts_with("1 app  idle  detached\n» Fix it\n2 lib.rs  job tune  unknown  ")
            && unanswered.ends_with("\nNo answer from systemctl.\n"),
        "{unanswered}"
    );
}

#[test]
fn a_log_is_followed_until_ctrl_c_returns_to_the_list() {
    let fx = Home::new();
    let id = id(30, 5);
    let log = add_job(&fx.home, &id, "train", "/c/app", true);
    let old: String = (1..=100).map(|i| format!("epoch {i}\n")).collect();

    session(&fx);
    set_job_state(&fx.short, &id, RUNNING);
    append(&log, old.as_bytes());

    let mut terminal = Terminal::attach(&fx, "");

    terminal.asked(1);
    terminal.press(b"2\n");
    terminal.shows("epoch 100\n");
    append(&log, b"\x1b[2J\x07new\n");
    terminal.shows("\r\x1b[K?[2J?new\n");
    append(&log, b" 10%\r 20%");
    terminal.shows(" 20%");
    // Typed for no reason, and as a paste would send it.
    terminal.press(b"1\nq\n\n");
    append(&log, b"\r 30%");
    terminal.shows("\r\x1b[K 30%");
    append(&log, b"\r 99%\ndone, no line break");
    terminal.shows("\r\x1b[K 99%\ndone, no line break");

    // As a command does that opens /dev/stdout anew.
    fs::write(&log, "afresh\n").unwrap();
    terminal.shows("\r\x1b[Kdone, no line break\n\r\x1b[Kafresh\n");

    terminal.press(b"1\n\x031\nq\n\n");

    let shown = terminal.asked(2);

    assert!(!shown.contains("epoch 60\n"), "{shown}");
    assert!(shown.contains("epoch 61\n"), "{shown}");
    assert!(!shown.contains("10%"), "{shown}");
    assert!(
        shown.contains("\n1 app  idle  detached\n» Fix it\n2 app  job train  running  "),
        "{shown}"
    );
    // Neither the session was chosen nor the list left by what was typed.
    assert!(!fx.file("attach-tmux").exists());
    terminal.press(b"q\n");
    assert!(wait_child(&mut terminal.script).success());
}

#[test]
fn the_end_of_a_job_ends_its_log() {
    let fx = Home::new();
    let id = id(30, 5);
    let log = add_job(&fx.home, &id, "train", "/c/app", false);

    session(&fx);
    set_job_state(&fx.short, &id, RUNNING);

    let mut terminal = Terminal::attach(&fx, "");

    terminal.asked(1);
    terminal.press(b"2\n");
    append(&log, b"epoch 1\n");
    terminal.shows("epoch 1\n");
    append(&log, b"killed");
    set_job_state(&fx.short, &id, "failed failed 1 143");

    let shown = terminal.asked(2);

    assert!(shown.contains("killed\n1 app  "), "{shown}");
    assert!(
        shown.contains("\n2 app  job train  exited 143  "),
        "{shown}"
    );
    assert!(
        shown.ends_with("\ntrain: the job has ended (exited 143).\n"),
        "{shown}"
    );

    // The log of a job that has ended shows and leaves at once.
    terminal.press(b"2\n");
    assert!(terminal.asked(3).contains("killed\n1 app  "));

    // A log that is gone is no end of the list.
    fs::remove_file(&log).unwrap();
    terminal.press(b"2\n");
    assert!(
        terminal
            .asked(4)
            .contains("\ntrain: could not follow the log: ")
    );
    terminal.press(b"q\n");
    assert!(wait_child(&mut terminal.script).success());
}

#[test]
fn a_systemctl_that_hangs_does_not_hold_up_ctrl_c() {
    let fx = Home::new();
    let id = id(30, 5);
    let log = add_job(&fx.home, &id, "train", "/c/app", false);

    append(&log, b"epoch 1\n");
    set_job_state(&fx.short, &id, RUNNING);

    let mut terminal = Terminal::attach(&fx, "tr");

    terminal.shows("epoch 1\n");
    fs::write(fx.file("states-hang"), "").unwrap();

    let questions = || fx.read("states-argv").lines().count();
    let before = questions();

    assert!(wait_until(|| questions() > before, WAIT));

    let pressed = Instant::now();

    terminal.press(CTRL_C);
    assert!(wait_child(&mut terminal.script).success());
    assert!(pressed.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_word_that_names_one_job_follows_it() {
    let fx = Home::new();
    let id = id(30, 5);
    let log = add_job(&fx.home, &id, "train", "/c/app", false);

    session(&fx);
    append(&log, b"epoch 1\n");
    set_job_state(&fx.short, &id, RUNNING);

    let mut terminal = Terminal::attach(&fx, "tr");

    terminal.shows("epoch 1\n");
    terminal.press(CTRL_C);
    assert!(wait_child(&mut terminal.script).success());

    // A job that runs in the repository of a session is offered beside it, one that has ended not.
    let mut terminal = Terminal::attach(&fx, "app");

    assert!(terminal.asked(1).contains("\n2 app  job train  running  "));
    terminal.press(b"q\n");
    assert!(wait_child(&mut terminal.script).success());
    assert!(!fx.file("attach-tmux").exists());

    set_job_state(&fx.short, &id, "active exited 1 0");

    let mut terminal = Terminal::attach(&fx, "app");

    assert!(wait_child(&mut terminal.script).success());
    assert!(fx.file("attach-tmux").exists());
}
