use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Stdio};
use std::{fs, thread};

use host_service::json_string;
use nix::unistd::{User, getuid};
use test_support::bash;

use crate::fixture::{Broker, DENIED, HOST_EXEC, PROMPT_TIMEOUT, UNIT, reply, request, run};

#[test]
fn allowed_streams_output_and_exit_code() {
    let b = Broker::start();

    assert_eq!(
        b.host_run("echo a; echo b >&2; exit 3"),
        run(3, "a\n", "b\n")
    );
    assert_eq!(b.zenity.prompts().len(), 1);
    let mode = fs::metadata(&b.sock).unwrap().permissions().mode();

    assert_eq!(mode & 0o077, 0, "socket mode {mode:o}");
}

#[test]
fn prompt_passes_the_timeout_to_zenity() {
    let b = Broker::start();

    b.zenity
        .set("hook", "printf '%s\\n' \"$@\" > \"${0%/*}/argv\"\n");
    assert_eq!(b.host_run("true"), run(0, "", ""));

    let argv = fs::read_to_string(b.zenity.path().with_file_name("argv")).unwrap();

    assert!(
        argv.lines()
            .any(|arg| arg == format!("--timeout={PROMPT_TIMEOUT}")),
        "{argv}"
    );
}

#[test]
fn denied_does_not_run() {
    let b = Broker::start();

    b.zenity.set("answer", "1");

    assert_eq!(b.host_run("touch marker"), run(125, "", DENIED));
    assert!(!b.root.join("marker").exists());
    assert_eq!(b.zenity.prompts().len(), 1);
}

#[test]
fn prompt_shows_resolved_cwd_and_runs_there() {
    let b = Broker::start();
    let real = b.path("sub");

    fs::create_dir(&real).unwrap();
    symlink(&real, b.path("link")).unwrap();

    assert_eq!(
        b.exchange(&request("pwd -P", &b.path("link"))),
        reply(0, &format!("{real}\n"), "")
    );
    let prompts = b.zenity.prompts();

    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].starts_with(&format!("Claude jail {UNIT} asks to run on the host as ")),
        "{}",
        prompts[0]
    );
    // The broker wraps a long cwd, so compare without its line breaks.
    assert!(
        prompts[0]
            .replace('\n', "")
            .ends_with(&format!("cwd: {real}pwd -P")),
        "{}",
        prompts[0]
    );
    assert!(
        b.log.last_log(&format!("{UNIT} exit 0 cmd=\"pwd -P\"")),
        "{:?}",
        b.log.lines()
    );
    assert_eq!(
        b.log.lines()[0],
        format!("{UNIT} allowed cwd=\"{real}\" cmd=\"pwd -P\"")
    );
}

#[test]
fn cwd_pinned_across_rename_during_prompt() {
    let b = Broker::start();
    let (old, new) = (b.path("pin"), b.path("pinned"));

    fs::create_dir(&old).unwrap();
    b.zenity
        .set("hook", &format!("mv '{old}' '{new}'; mkdir '{old}'\n"));

    assert_eq!(
        b.exchange(&request("pwd -P", &old)),
        reply(0, &format!("{new}\n"), "")
    );
}

#[test]
fn prompt_wraps_long_lines() {
    let b = Broker::start();
    let cmd: String = (b'a'..=b'z').cycle().take(1000).map(char::from).collect();

    assert_eq!(b.host_run(&cmd).0, 127);
    let prompts = b.zenity.prompts();
    let (_, block) = prompts[0].rsplit_once("\n\n").unwrap();

    assert!(block.split('\n').all(|line| line.len() <= 100), "{block}");
    assert_eq!(block.replace('\n', ""), cmd);
}

#[test]
fn prompt_lists_writable_roots_with_home_abbreviated() {
    let b = Broker::spawn(&bash(), |base, command| {
        command.env("HOME", base);
    });

    assert_eq!(b.host_run("true").0, 0);
    let prompt = &b.zenity.prompts()[0];
    let user = User::from_uid(getuid()).unwrap().unwrap().name;

    assert_eq!(
        *prompt,
        format!(
            "Claude jail {UNIT} asks to run on the host as {user} (sudo = root, no password); \
             the jail can write to: ~/root, ~/extra.\n\ncwd: {}\n\ntrue",
            b.root()
        )
    );
    assert!(
        prompt.contains("the jail can write to: ~/root, ~/extra."),
        "{prompt}"
    );
    assert!(!prompt.contains("orchestrator"), "{prompt}");
}

#[test]
fn meta_prompt_names_the_orchestrator_and_the_task() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.arg("--meta").arg("t");
    });

    assert_eq!(b.host_run("true").0, 0);
    b.zenity.set("answer", "1");
    assert_eq!(b.host_run("true"), run(125, "", DENIED));
    let prompt = &b.zenity.prompts()[0];

    assert!(
        prompt.starts_with(&format!(
            "Claude jail {UNIT}, the meta orchestrator of task t, asks to run on the host as "
        )),
        "{prompt}"
    );
    assert!(
        prompt.contains("; this task's jails can write to: "),
        "{prompt}"
    );
    for kind in ["allowed", "denied"] {
        let line = format!("{UNIT} {kind} meta=t cwd=\"{}\" cmd=\"true\"", b.root());

        assert!(b.log.logged(&line), "{:?}", b.log.lines());
    }
}

const FORGING_ROOTS: [&str; 2] = ["x\ncwd: /etc", "a, ~/b"];

fn add_forging_roots(base: &Path, command: &mut Command) {
    command.env("HOME", base);
    for name in FORGING_ROOTS {
        fs::create_dir_all(base.join(name)).unwrap();
        command.arg(base.join(name));
    }
}

#[test]
fn prompt_escapes_writable_roots_that_could_forge_lines() {
    let b = Broker::spawn(&bash(), add_forging_roots);

    assert_eq!(b.host_run("true").0, 0);
    let prompt = &b.zenity.prompts()[0];
    let (first, rest) = prompt.split_once("\n\n").unwrap();

    assert!(!first.contains('\n'), "{prompt}");
    for name in FORGING_ROOTS {
        assert!(
            first.contains(&json_string(&format!("~/{name}"))),
            "{prompt}"
        );
    }
    assert_eq!(rest, format!("cwd: {}\n\ntrue", b.root()));
}

#[test]
fn meta_prompt_escapes_writable_roots() {
    let b = Broker::spawn(&bash(), |base, command| {
        add_forging_roots(base, command);
        command.arg("--meta").arg("t");
    });

    assert_eq!(b.host_run("true").0, 0);
    let prompt = &b.zenity.prompts()[0];

    assert!(prompt.contains(&json_string("~/a, ~/b")), "{prompt}");
}

#[test]
fn command_text_cannot_claim_the_meta_orchestrator() {
    let b = Broker::start();
    let cmd = "true , the meta orchestrator of task t, asks";

    assert_eq!(b.host_run(cmd).0, 0);
    let prompt = &b.zenity.prompts()[0];

    assert!(
        prompt.starts_with(&format!("Claude jail {UNIT} asks to run")),
        "{prompt}"
    );
    assert!(
        b.log.last_log(&format!("{UNIT} exit 0 cmd=\"{cmd}\"")),
        "{:?}",
        b.log.lines()
    );
    assert!(
        b.log.lines().iter().all(|line| !line.contains("meta=")),
        "{:?}",
        b.log.lines()
    );
}

#[test]
fn terminal_prompt_allows_and_shows_the_command() {
    let b = Broker::start_in_terminal(true);
    let cmd = "echo ${TMUX-u}${TMUX_PANE-u}${CLAUDE_JAIL_TMUX-u}${CLAUDE_PROMPT_DISPLAY-u}${CLAUDE_PROMPT_ORIGIN-u}";

    let (result, question) = thread::scope(|s| {
        let result = s.spawn(|| b.host_run(cmd));
        let question = b.tmux.answer("allow");

        (result.join().unwrap(), question)
    });

    assert_eq!(result, run(0, "uuuuu\n", ""));
    assert!(b.zenity.prompts().is_empty());
    assert!(question[4].ends_with(cmd), "{question:?}");
}

#[test]
fn terminal_prompt_deny_refuses() {
    let b = Broker::start_in_terminal(true);

    let result = thread::scope(|s| {
        let result = s.spawn(|| b.host_run("touch marker"));

        b.tmux.answer("deny");

        result.join().unwrap()
    });

    assert_eq!(result, run(125, "", DENIED));
    assert!(!b.root.join("marker").exists());
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn terminal_environment_without_tmux_option_uses_zenity() {
    let b = Broker::start_in_terminal(false);

    assert_eq!(b.host_run("true"), run(0, "", ""));
    assert_eq!(b.zenity.prompts().len(), 1);
    assert!(b.tmux.calls().is_empty());
}

#[test]
fn prompt_without_a_terminal_exits_1_silently() {
    let out = Command::new(HOST_EXEC)
        .args(["prompt", "/nonexistent/prompt.sock"])
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}
