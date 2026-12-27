use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::{Command, Stdio};
use std::{fs, thread};

use host_service::json_string;
use nix::unistd::{User, getuid};
use test_support::bash;

use crate::fixture::{
    Broker, DENIED, HOST_EXEC, HOST_RUN, PROMPT_TIMEOUT, REASON, UNIT, finished, reply, request,
    run,
};

const LABEL: &str = "Unchecked reason from the session:\n";
const MARK: &str = "» ";
const ROW: usize = 71;

/// The blocks of a prompt: who asks, the command, where it runs, the reason and the writable
/// directories.
pub(crate) fn blocks(prompt: &str) -> [&str; 5] {
    prompt
        .split("\n\n")
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|_| panic!("{prompt}"))
}

/// The sentence and the list of a block of writable directories that quotes the list.
pub(crate) fn quoted_list(block: &str) -> (String, String) {
    let (sentence, list) = block.split_at(block.find(MARK).unwrap());

    (sentence.trim_end().replace('\n', " "), unquoted(list))
}

/// ASCII `text` as the prompt quotes it.
pub(crate) fn quoted(text: &str) -> String {
    text.as_bytes()
        .chunks(ROW)
        .map(|row| format!("{MARK}{}", str::from_utf8(row).unwrap()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn unquoted(block: &str) -> String {
    block
        .split('\n')
        .map(|row| {
            let text = row.strip_prefix(MARK).unwrap();

            assert!(text.len() <= ROW, "{block}");
            text
        })
        .collect()
}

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
fn prompt_passes_the_timeout_no_wrap_and_a_utf8_locale_to_zenity() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.env("LC_ALL", "C");
    });

    b.zenity.set(
        "hook",
        "printf '%s\\n' \"$@\" \"$LC_CTYPE\" \"LC_ALL ${LC_ALL-unset}\" > \"${0%/*}/argv\"\n",
    );
    assert_eq!(b.host_run("true"), run(0, "", ""));

    let argv = fs::read_to_string(b.zenity.path().with_file_name("argv")).unwrap();

    for want in [
        &*format!("--timeout={PROMPT_TIMEOUT}"),
        "--no-wrap",
        "C.UTF-8",
        "LC_ALL unset",
    ] {
        assert!(argv.lines().any(|arg| arg == want), "{want}: {argv}");
    }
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
    let [who, command, cwd, reason, roots] = blocks(&prompts[0]);

    assert!(
        who.starts_with(&format!("Claude jail {UNIT} asks to run on the host as")),
        "{who}"
    );
    assert_eq!(command, "» pwd -P");
    assert_eq!(cwd, format!("cwd:\n{}", quoted(&real)));
    assert_eq!(reason, format!("{LABEL}{MARK}{REASON}"));
    assert!(roots.starts_with("The jail can write to:"), "{roots}");
    assert!(
        b.log.last_log(&format!("{UNIT} exit 0 cmd=\"pwd -P\"")),
        "{:?}",
        b.log.lines()
    );
    assert_eq!(
        b.log.lines()[0],
        format!("{UNIT} allowed cwd=\"{real}\" cmd=\"pwd -P\" reason=\"{REASON}\"")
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
    let [_, command, ..] = blocks(&prompts[0]);

    assert_eq!(unquoted(command), cmd);
}

#[test]
fn a_padded_command_cannot_forge_the_prompts_own_rows() {
    let b = Broker::start();
    let label = LABEL.trim();
    let cmd = format!(
        "{:ROW$}{:ROW$}{:ROW$}{:ROW$}; echo ran",
        "true", "cwd:", label, "list the failed units"
    );

    assert_eq!(b.host_run(&cmd), run(0, "ran\n", ""));

    let prompt = &b.zenity.prompts()[0];
    let rows: Vec<&str> = prompt.lines().map(str::trim_end).collect();
    let [_, command, cwd, reason, _] = blocks(prompt);

    assert_eq!(
        command.lines().map(str::trim_end).collect::<Vec<_>>(),
        [
            "» true",
            "» cwd:",
            &format!("» {label}"),
            "» list the failed units",
            "» ; echo ran",
        ]
    );
    assert_eq!(cwd, format!("cwd:\n{}", quoted(&b.root())));
    assert_eq!(reason, format!("{LABEL}{MARK}{REASON}"));
    assert_eq!(rows.iter().filter(|row| **row == label).count(), 1);
    assert_eq!(rows.iter().filter(|row| **row == "cwd:").count(), 1);
}

#[test]
fn longest_values_fit_the_request_and_are_shown_whole() {
    let b = Broker::start();
    // JSON doubles every backslash, the most an allowed character can grow.
    let cmd = format!(": {}", "\\".repeat(998));
    let reason = "\\".repeat(120);
    let parent = b.path(&"\\".repeat(100));
    let cwd = format!("{parent}/{}", "\\".repeat(299 - parent.len()));

    fs::create_dir_all(&cwd).unwrap();

    let out = Command::new(HOST_RUN)
        .args(["--reason", &reason, &cmd])
        .current_dir(&cwd)
        .env("CLAUDE_HOST_EXEC_SOCK", &b.sock)
        .output()
        .unwrap();

    assert_eq!(finished(out), run(0, "", ""));

    let prompts = b.zenity.prompts();
    let [_, command, dir, shown, _] = blocks(&prompts[0]);

    assert_eq!(unquoted(shown.strip_prefix(LABEL).unwrap()), reason);
    assert_eq!(unquoted(dir.strip_prefix("cwd:\n").unwrap()), cwd);
    assert_eq!(unquoted(command), cmd);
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
        prompt.replace('\n', " "),
        format!(
            "Claude jail {UNIT} asks to run on the host as {user} (sudo = root, no password):\
             \n\n» true\n\ncwd:\n{}\n\n{LABEL}{MARK}{REASON}\n\n\
             The jail can write to: ~/root, ~/extra.",
            quoted(&b.root())
        )
        .replace('\n', " ")
    );
    assert!(
        prompt.lines().all(|row| row.chars().count() <= ROW + 2),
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
    let [who, .., roots] = blocks(prompt);

    assert!(
        who.replace('\n', " ").starts_with(&format!(
            "Claude jail {UNIT}, the meta orchestrator of task t, asks to run on the host as "
        )),
        "{prompt}"
    );
    assert!(
        roots.starts_with("This task's jails can write to:"),
        "{prompt}"
    );
    for kind in ["allowed", "denied"] {
        let line = format!(
            "{UNIT} {kind} meta=t cwd=\"{}\" cmd=\"true\" reason=\"{REASON}\"",
            b.root()
        );

        assert!(b.log.logged(&line), "{:?}", b.log.lines());
    }
}

// Without a mark, each of these names could begin a row with the prompt's own words.
pub(crate) fn forging_roots() -> [String; 4] {
    [
        "x\ncwd: /etc".into(),
        "a, ~/b".into(),
        format!("{:ROW$}{:ROW$}{}", "pad", "cwd:", LABEL.trim()),
        format!("{}/cwd:{}", "l".repeat(ROW - 3), "l".repeat(ROW)),
    ]
}

/// Asks with `name` as one more writable root and returns the list of the roots.
fn listed_roots(name: &str, meta: bool) -> String {
    let b = Broker::spawn(&bash(), |base, command| {
        fs::create_dir_all(base.join(name)).unwrap();
        command.env("HOME", base).arg(base.join(name));

        if meta {
            command.arg("--meta").arg("t");
        }
    });

    assert_eq!(b.host_run("true").0, 0);

    let prompt = &b.zenity.prompts()[0];
    let [_, command, cwd, reason, roots] = blocks(prompt);
    let (sentence, list) = quoted_list(roots);

    assert_eq!(command, "» true");
    assert_eq!(cwd, format!("cwd:\n{}", quoted(&b.root())));
    assert_eq!(reason, format!("{LABEL}{MARK}{REASON}"));
    assert_eq!(
        sentence,
        if meta {
            "This task's jails can write to:"
        } else {
            "The jail can write to:"
        }
    );

    list
}

/// `name` in the home directory as the list of the roots shows it.
pub(crate) fn shown_root(name: &str) -> String {
    let shown = format!("~/{name}");

    if name.contains(['\n', ',']) {
        json_string(&shown)
    } else {
        shown
    }
}

#[test]
fn prompt_marks_every_row_of_writable_roots_that_could_forge_rows() {
    for meta in [false, true] {
        for name in forging_roots() {
            assert_eq!(
                listed_roots(&name, meta),
                format!("~/root, ~/extra, {}", shown_root(&name))
            );
        }
    }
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
    let cmd = "echo ${TMUX-u}${TMUX_PANE-u}${CLAUDE_JAIL_TMUX-u}${CLAUDE_JAIL_DIR-u}${CLAUDE_PROMPT_DISPLAY-u}${CLAUDE_PROMPT_ORIGIN-u}";

    let (result, question) = thread::scope(|s| {
        let result = s.spawn(|| b.host_run(cmd));
        let question = b.tmux.answer("allow");

        (result.join().unwrap(), question)
    });

    assert_eq!(result, run(0, "uuuuuu\n", ""));
    assert!(b.zenity.prompts().is_empty());
    assert_eq!(blocks(&question[4])[1], quoted(cmd));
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
fn a_command_nobody_is_attached_for_does_not_run_and_is_no_denial() {
    let b = Broker::start_in_terminal(true);

    b.tmux.set("list-clients", "", 0);

    assert_eq!(
        b.host_run("touch marker"),
        run(
            125,
            "",
            "host-run: undecided, no terminal could answer the prompt in time\n"
        )
    );
    assert!(!b.root.join("marker").exists());
    assert!(b.zenity.prompts().is_empty());
    assert!(b.log.last_log(&format!(
        "{UNIT} no-terminal cwd=\"{}\" cmd=\"touch marker\" reason=\"{REASON}\"",
        b.root()
    )));
    assert_eq!(b.log.lines().len(), 1);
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
