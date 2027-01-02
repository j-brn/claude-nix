use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use std::{fs, thread};

use serde_json::{Value, json};
use test_support::{bash, wait_until};

use crate::fixture::{
    Broker, DENIED, HOST_RUN, REASON, UNIT, finished, in_terminal, line, reply, request, run,
};
use crate::prompt::quoted;
use crate::unlock::{WAITS, with_unlock};

pub(crate) const NOT_GRANTED: &str = "host-run: not in the away grant; /back ends it\n";
const UNSHOWN: &str = "host-run: undecided, no terminal could answer the prompt in time, or none \
                       could show it and no dialog could show it whole\n";
pub(crate) const GRANTED: &str = "granted for 60 minutes\n";
const BUILDS: &str = "Builds and activates as root whatever that branch holds then, including \
                      commits these sessions push after you approve.";

pub(crate) fn entry(cmd: &str, cwd: &str, runs: u32) -> Value {
    json!({ "cmd": cmd, "cwd": cwd, "runs": runs })
}

pub(crate) fn grant(commands: &[Value]) -> Value {
    json!({ "grant": "request", "mode": "away", "minutes": 60, "reason": REASON, "commands": commands })
}

pub(crate) fn revoke() -> Value {
    json!({ "grant": "revoke" })
}

/// A broker whose user approved `runs` of `cmd` in the root.
fn granted(cmd: &str, runs: u32) -> Broker {
    let b = Broker::start();

    b.grant(&[entry(cmd, &b.root(), runs)]);

    b
}

impl Broker {
    pub(crate) fn grant(&self, commands: &[Value]) {
        assert_eq!(self.exchange(&line(grant(commands))), reply(0, GRANTED, ""));
    }

    fn host_grant(&self, request: &str) -> (i32, String, String) {
        finished(
            Command::new(HOST_RUN)
                .args(["--grant", request])
                .env("CLAUDE_HOST_EXEC_SOCK", &self.sock)
                .output()
                .unwrap(),
        )
    }

    fn is_refused(&self, cmd: &str) {
        assert_eq!(self.host_run(cmd), run(125, "", NOT_GRANTED), "{cmd}");
    }
}

#[test]
fn a_granted_command_runs_without_a_prompt_until_its_runs_are_spent() {
    let b = Broker::start();
    let root = b.root();
    let request = grant(&[entry("echo a", &root, 2), entry("exit 3", &root, 1)]);

    assert_eq!(b.host_grant(&request.to_string()), run(0, GRANTED, ""));
    assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
    assert_eq!(b.host_run("exit 3"), run(3, "", ""));
    assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
    b.is_refused("echo a");
    b.is_refused("exit 3");
    assert_eq!(b.zenity.prompts().len(), 1);

    for logged in [
        format!("allowed grant mode=away minutes=60 commands=2 jobs=0 reason=\"{REASON}\""),
        format!("allowed grant runs=2 cwd=\"{root}\" cmd=\"echo a\""),
        format!("allowed grant runs=1 cwd=\"{root}\" cmd=\"exit 3\""),
        format!("granted left=1 cwd=\"{root}\" cmd=\"echo a\" reason=\"{REASON}\""),
        format!("granted left=0 cwd=\"{root}\" cmd=\"echo a\" reason=\"{REASON}\""),
        format!("refused reason=not-granted cwd=\"{root}\" cmd=\"echo a\""),
    ] {
        assert!(
            b.log.logged(&format!("{UNIT} {logged}")),
            "{logged} {:?}",
            b.log.lines()
        );
    }
}

#[test]
fn only_the_exact_command_in_the_exact_directory_matches() {
    let b = granted("echo a", 1);
    let root = b.root();
    let sub = b.path("sub");

    fs::create_dir(&sub).unwrap();
    symlink(&root, b.path("link")).unwrap();

    for cmd in ["echo  a", "echo a ", "echo b", "echo A"] {
        b.is_refused(cmd);
    }

    // The last ones are the granted directory, named through paths whose lookup would tell
    // whether another one exists.
    for cwd in [
        &sub,
        "/",
        "/missing",
        &b.path("link"),
        &format!("{root}/"),
        &format!("/etc/..{root}"),
        &format!("/missing/..{root}"),
    ] {
        assert_eq!(
            b.exchange(&request("echo a", cwd)),
            reply(125, "", NOT_GRANTED),
            "{cwd}"
        );
    }

    assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
    assert_eq!(b.zenity.prompts().len(), 1);
}

#[test]
fn a_missing_or_replaced_directory_starts_nothing_and_spends_no_run() {
    let b = Broker::start();
    let (sub, other) = (b.path("sub"), b.path("other"));
    let request = request("touch marker", &sub);
    let refused = || assert_eq!(b.exchange(&request), reply(125, "", NOT_GRANTED));

    fs::create_dir(&sub).unwrap();
    fs::create_dir(&other).unwrap();
    b.grant(&[entry("touch marker", &sub, 1)]);
    fs::remove_dir(&sub).unwrap();
    refused();

    for target in [&*other, "/", "/missing"] {
        symlink(target, &sub).unwrap();
        refused();
        fs::remove_file(&sub).unwrap();
    }

    assert!(!Path::new(&other).join("marker").exists());
    assert!(wait_until(|| b.log.lines().len() == 6, 20));
    assert_eq!(
        b.log.lines()[2..],
        vec![format!("{UNIT} refused reason=not-granted cwd=\"{sub}\" cmd=\"touch marker\""); 4]
    );

    fs::create_dir(&sub).unwrap();
    assert_eq!(b.exchange(&request), reply(0, "", ""));
    refused();
}

#[test]
fn a_refused_request_does_not_tell_whether_a_host_path_exists() {
    let b = Broker::start();
    let root = b.root();
    let refused = |cwd: &str| {
        let commands = [entry("true", &root, 1), entry("true", cwd, 1)];
        let answer = b.exchange(&line(grant(&commands)));

        assert_eq!(answer.0, Some(125));
        answer.2
    };

    symlink(format!("/etc/..{root}"), b.path("link")).unwrap();

    let outside = refused("/");

    for cwd in [
        &format!("/etc/..{root}"),
        &format!("/missing/..{root}"),
        &b.path("link"),
        &format!("{root}/"),
    ] {
        assert_eq!(refused(cwd), outside, "{cwd}");
    }

    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn nothing_else_prompts_from_the_grant_until_the_revoke() {
    let b = granted("true", 1);

    assert_eq!(b.host_run("true"), run(0, "", ""));

    for cmd in ["true", "echo other"] {
        b.is_refused(cmd);
    }

    assert_eq!(
        b.start_job("train"),
        run(125, "", &NOT_GRANTED.replace("host-run", "jail-job"))
    );
    assert_eq!(
        b.job(&["list"]),
        run(0, "this repository has no jobs\n", "")
    );
    assert_eq!(b.zenity.prompts().len(), 1);
    assert!(!b.launched());
    assert!(b.log.logged(&format!(
        "{UNIT} refused reason=not-granted cwd=\"{}\" cmd=\"python train.py\"",
        b.root()
    )));

    assert_eq!(b.host_grant(&revoke().to_string()), run(0, "revoked\n", ""));
    assert!(b.log.logged(&format!("{UNIT} revoked left=0")));
    assert_eq!(b.host_run("echo other"), run(0, "other\n", ""));
    assert_eq!(b.start_job("train").0, 0);
    assert_eq!(b.zenity.prompts().len(), 3);
}

#[test]
fn a_revoke_ends_the_runs_that_are_left() {
    let b = granted("echo a", 9);

    assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));
    b.zenity.set("answer", "1");
    assert_eq!(b.host_run("echo a"), run(125, "", DENIED));
    // There may be none, as after a restart of the session.
    assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));
}

// The shortest grant lasts a minute.
#[test]
fn a_grant_past_its_deadline_runs_nothing_and_still_prevents_every_prompt() {
    let b = Broker::start();
    let mut request = grant(&[entry("true", &b.root(), 9)]);

    request["minutes"] = json!(1);
    // Counted from the answer and not from the request.
    b.zenity.set("hook", "sleep 3\n");
    assert_eq!(b.exchange(&line(request)).0, Some(0));
    thread::sleep(Duration::from_secs(57));
    assert_eq!(b.host_run("true"), run(0, "", ""));
    thread::sleep(Duration::from_secs(4));

    b.is_refused("true");
    b.is_refused("echo other");
    assert_eq!(b.start_job("train").0, 125);
    assert_eq!(b.zenity.prompts().len(), 1);
}

#[test]
fn two_requests_for_one_run_start_one() {
    let b = granted("echo ran >> marker", 1);
    let mut codes: Vec<i32> = thread::scope(|s| {
        let requests: Vec<_> = (0..8)
            .map(|_| s.spawn(|| b.host_run("echo ran >> marker").0))
            .collect();

        requests.into_iter().map(|r| r.join().unwrap()).collect()
    });

    codes.sort_unstable();
    assert_eq!(codes, [0, 125, 125, 125, 125, 125, 125, 125]);
    assert_eq!(fs::read_to_string(b.path("marker")).unwrap(), "ran\n");
}

#[test]
fn a_run_that_fails_to_start_stays_spent() {
    let b = Broker::spawn(Path::new("/missing/bash"), |_, _| {});

    b.grant(&[entry("true", &b.root(), 1)]);

    let (code, _, err) = b.host_run("true");

    assert_eq!(code, 125);
    assert!(err.starts_with("host-run: could not start: "), "{err}");
    b.is_refused("true");
}

#[test]
fn the_reason_of_a_granted_run_is_checked_and_free() {
    let b = granted("true", 1);
    let with = |reason: &str| line(json!({ "cmd": "true", "cwd": b.root(), "reason": reason }));

    assert!(b.exchange(&with("short")).2.contains("the reason must be"));
    assert_eq!(b.exchange(&with("another valid reason")), reply(0, "", ""));
}

#[test]
fn a_granted_run_neither_waits_for_the_vault_nor_raises_its_screen() {
    let b = Broker::spawn(&bash(), |base, command| {
        with_unlock(base, command);
        in_terminal(command);
        command.arg("--tmux").arg(base.join("tmux"));
        command.env("CLAUDE_UNLOCK_PIPE", "/inherited");
    });
    let cmd = "echo ${CLAUDE_UNLOCK_PIPE-none} $((EPOCHSECONDS - CLAUDE_UNLOCK_UNTIL < 5 && CLAUDE_UNLOCK_UNTIL <= EPOCHSECONDS))";

    thread::scope(|s| {
        let request = s.spawn(|| b.grant(&[entry(cmd, &b.root(), 1)]));

        b.tmux.answer("allow");
        request.join().unwrap();
    });

    assert_eq!(b.host_run(cmd), run(0, "none 1\n", ""));
    assert_eq!(b.tmux.showings(), 1);
}

#[test]
fn an_unlock_screen_of_an_earlier_command_blocks_neither_a_granted_run_nor_a_revoke() {
    let b = Broker::spawn(&bash(), |base, command| {
        with_unlock(base, command);
        in_terminal(command);
        command.arg("--tmux").arg(base.join("tmux"));
    });

    thread::scope(|s| {
        let earlier =
            s.spawn(|| b.host_run(&format!("until [[ -e go ]]; do sleep 0.1; done; {WAITS}")));

        b.tmux.answer("allow");
        assert!(wait_until(|| b.log.lines().len() == 1, 20));

        let granted = s.spawn(|| b.grant(&[entry("echo a", &b.root(), 1)]));

        assert!(wait_until(|| b.tmux.showings() == 2, 20));
        b.tmux.answer("allow");
        granted.join().unwrap();
        fs::write(b.path("go"), "").unwrap();
        assert!(wait_until(|| b.tmux.showings() == 3, 20));

        let (screen, _) = b.tmux.question();

        assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
        b.is_refused("echo b");
        assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));
        assert!(b.host_run("echo a").2.contains("unlock screen"));
        fs::write(b.path("open"), "").unwrap();
        assert_eq!(earlier.join().unwrap(), run(0, "", ""));
        drop(screen);
    });
}

#[test]
fn a_request_while_there_is_a_grant_is_refused_without_a_prompt() {
    let b = granted("echo a", 1);
    let exists = "host-run: there is an away grant already; revoke it first\n";

    for commands in [&[entry("echo b", &b.root(), 1)][..], &[]] {
        assert_eq!(b.exchange(&line(grant(commands))), reply(125, "", exists));
    }

    assert!(b.log.logged(&format!("{UNIT} refused reason=grant-exists")));
    b.is_refused("echo b");
    assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
    assert_eq!(b.zenity.prompts().len(), 1);

    assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));
    b.grant(&[entry("echo b", &b.root(), 1)]);
    assert_eq!(b.host_run("echo b"), run(0, "b\n", ""));
}

#[test]
fn a_revoke_cancels_a_request_at_its_prompt() {
    let b = Broker::start();
    let request = line(grant(&[entry("true", &b.root(), 1)]));

    b.zenity.hold_prompt();

    thread::scope(|s| {
        let requested = s.spawn(|| b.exchange(&request));

        assert!(b.zenity.entered());
        assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));
        b.zenity.set("release", "");
        assert_eq!(
            requested.join().unwrap(),
            reply(
                125,
                "",
                "host-run: not granted, a revoke or another grant came first\n"
            )
        );
    });
    assert!(b.log.logged(&format!(
        "{UNIT} cancelled grant mode=away minutes=60 commands=1 jobs=0 reason=\"{REASON}\""
    )));
    b.zenity.set("answer", "1");
    assert_eq!(b.host_run("true"), run(125, "", DENIED));
}

#[test]
fn a_request_without_a_yes_stores_nothing() {
    let b = Broker::start_in_terminal(true);
    let request = || line(grant(&[entry("true", &b.root(), 1)]));
    // It would be refused at once if there was a grant.
    let prompts = |showings| {
        thread::scope(|s| {
            let command = s.spawn(|| b.host_run("true"));

            assert!(wait_until(|| b.tmux.showings() == showings, 20));
            b.tmux.answer("deny");
            assert_eq!(command.join().unwrap(), run(125, "", DENIED));
        });
    };

    thread::scope(|s| {
        let denied = s.spawn(|| b.exchange(&request()));

        b.tmux.answer("deny");
        assert_eq!(denied.join().unwrap(), reply(125, "", DENIED));
    });
    prompts(2);

    thread::scope(|s| {
        s.spawn(|| {
            let conn = b.connect(&request());

            assert!(wait_until(|| b.tmux.showings() == 3, 20));

            let (mut stream, _) = b.tmux.question();

            drop(conn);
            // The prompt may have closed already.
            let _ = stream.write_all(b"allow\n");
        });
    });
    assert!(b.log.logged(&format!(
        "{UNIT} gone grant mode=away minutes=60 commands=1 jobs=0 reason=\"{REASON}\""
    )));
    prompts(4);

    let b = Broker::spawn_with_timeout("1", &bash(), |base, command| {
        in_terminal(command);
        command.arg("--tmux").arg(base.join("tmux"));
    });
    b.tmux.set("list-clients", "", 0);
    assert_eq!(
        b.exchange(&line(grant(&[entry("true", &b.root(), 1)]))),
        reply(125, "", UNSHOWN)
    );
    assert_eq!(
        b.host_run("true"),
        run(
            125,
            "",
            "host-run: undecided, no terminal could answer the prompt in time\n"
        )
    );
}

#[test]
fn a_grant_of_no_command_needs_no_prompt() {
    let b = Broker::start();

    b.grant(&[]);
    b.is_refused("true");
    assert!(b.zenity.prompts().is_empty());
    assert!(b.log.logged(&format!(
        "{UNIT} unasked grant mode=away minutes=60 commands=0 jobs=0 reason=\"{REASON}\""
    )));
}

#[test]
fn a_request_beyond_the_limits_is_refused_without_a_prompt() {
    let b = Broker::start();
    let root = b.root();
    let long = format!("{root}/{}/{}", "d".repeat(200), "d".repeat(100));
    let one = || entry("true", &root, 1);
    let with = |key: &str, value: Value| {
        let mut request = grant(&[one()]);

        request[key] = value;
        request
    };
    let many = |count: usize| {
        let commands: Vec<Value> = (0..count)
            .map(|i| entry(&format!("echo {i}"), &root, 1))
            .collect();

        grant(&commands)
    };
    let mut extra = one();
    let mut array = grant(&[]);
    let mut without_mode = grant(&[one()]);

    fs::create_dir_all(&long).unwrap();
    symlink(&root, b.path("link")).unwrap();
    symlink("/", b.path("up")).unwrap();
    extra["x"] = json!(1);
    array["commands"] = json!({ "cmd": "true" });
    without_mode.as_object_mut().unwrap().remove("mode");

    let cases = [
        (with("minutes", json!(0)), "bad-grant"),
        (with("minutes", json!(1441)), "bad-grant"),
        (with("minutes", json!(-1)), "json"),
        (with("minutes", json!(1.5)), "json"),
        (with("reason", json!("short")), "bad-reason"),
        (many(5), "bad-grant"),
        (grant(&[entry("true", &root, 0)]), "bad-grant"),
        (grant(&[entry("true", &root, 10)]), "bad-grant"),
        (grant(&[one(), one()]), "bad-grant"),
        (
            grant(&[one(), entry("true", &b.path("link"), 2)]),
            "cwd-missing",
        ),
        (grant(&[entry("", &root, 1)]), "length"),
        (grant(&[entry(&"x".repeat(1001), &root, 1)]), "length"),
        (grant(&[entry("a\nb", &root, 1)]), "control-char"),
        (grant(&[entry("\u{430}", &root, 1)]), "control-char"),
        (grant(&[entry("true", "relative", 1)]), "cwd-outside"),
        (grant(&[one(), entry("true", "/", 1)]), "cwd-outside"),
        (grant(&[entry("true", &b.path("up"), 1)]), "cwd-missing"),
        (grant(&[entry("true", &b.path("no"), 1)]), "cwd-missing"),
        (grant(&[entry("true", &long, 1)]), "cwd-length"),
        (with("x", json!(1)), "json"),
        (with("job", json!("list")), "json"),
        (grant(&[extra]), "json"),
        (grant(&[json!({ "cmd": "true", "cwd": root })]), "json"),
        (array, "json"),
        (without_mode, "json"),
        (with("mode", json!("other")), "json"),
        (json!({ "grant": "revoke", "x": 1 }), "json"),
        (json!({ "grant": "other" }), "json"),
        (
            grant(&vec![entry(&"x".repeat(1000), &root, 1); 4]),
            "length",
        ),
    ];

    for (count, (request, reason)) in cases.iter().enumerate() {
        let (code, out, err) = b.exchange(&line(request.clone()));

        assert!(
            code == Some(125) && out.is_empty() && err.starts_with("host-run: "),
            "{request} {err}"
        );
        assert!(wait_until(|| b.log.lines().len() == count + 1, 5));
        assert!(
            b.log.lines()[count].starts_with(&format!("{UNIT} invalid reason={reason} cmd=")),
            "{request} {:?}",
            b.log.lines()[count]
        );
    }

    assert!(b.zenity.prompts().is_empty());
    // None of them stored a grant.
    assert_eq!(b.host_run("true"), run(0, "", ""));
}

#[test]
fn the_highest_limits_are_accepted() {
    let b = Broker::start();
    let commands: Vec<Value> = (0..4)
        .map(|i| entry(&format!("echo {i}"), &b.root(), 9))
        .collect();
    let mut request = grant(&commands);

    request["minutes"] = json!(1440);
    assert_eq!(
        b.exchange(&line(request)),
        reply(0, "granted for 1440 minutes\n", "")
    );
    assert_eq!(b.exchange(&line(revoke())).0, Some(0));
    b.grant(&[entry(&format!("{:1000}", "true"), &b.root(), 1)]);
}

#[test]
fn the_prompt_shows_the_whole_grant() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.arg("--meta").arg("t");
    });
    let sub = b.path("sub");
    // Its second row looks like the prompt's own.
    let long = format!("{:71}{:71}: {}", "true;", "cwd:", "y".repeat(300));

    fs::create_dir(&sub).unwrap();

    let mut request = grant(&[entry(&long, &b.root(), 3), entry("echo b", &sub, 1)]);

    request["minutes"] = json!(570);
    assert_eq!(b.exchange(&line(request)).0, Some(0));

    let prompts = b.zenity.prompts();
    let blocks: Vec<&str> = prompts[0].split("\n\n").collect();
    let [who, first, second, warning, reason, roots, rest] = blocks[..] else {
        panic!("{}", prompts[0]);
    };
    let who = who.replace('\n', " ");

    assert!(
        who.starts_with(&format!(
            "Claude jail {UNIT}, the meta orchestrator of task t, asks to run these commands on \
             the host as "
        )),
        "{who}"
    );
    assert!(
        who.ends_with(
            " (sudo = root, no password) without asking again, for 9 h 30 min after you approve:"
        ),
        "{who}"
    );
    assert_eq!(
        first,
        format!(
            "Command 1 of 2, runs: 3\n{}\ncwd:\n{}",
            quoted(&long),
            quoted(&b.root())
        )
    );
    assert_eq!(
        second,
        format!("Command 2 of 2, runs: 1\n» echo b\ncwd:\n{}", quoted(&sub))
    );
    assert_eq!(
        warning.replace('\n', " "),
        "Each runs in a directory the session can write. Files it reads there can change after \
         you approve."
    );
    assert_eq!(
        reason,
        format!("Unchecked reason from the session:\n» {REASON}")
    );
    assert!(roots.starts_with("This task's jails can write to:"));
    assert_eq!(rest, "Everything else is refused until /back.");
    assert!(b.log.logged(&format!(
        "{UNIT} allowed meta=t grant runs=1 cwd=\"{sub}\" cmd=\"echo b\""
    )));
}

#[test]
fn the_prompt_says_what_a_switch_activates() {
    for (cmd, builds) in [
        ("nixos-rebuild build", true),
        ("deploy --sudo", true),
        ("echo rebuild", false),
    ] {
        let b = Broker::start();

        b.grant(&[entry("true", &b.root(), 1), entry(cmd, &b.root(), 1)]);
        assert_eq!(
            b.zenity.prompts()[0].replace('\n', " ").contains(BUILDS),
            builds,
            "{cmd}"
        );
    }
}

/// Four commands that no dialog shows whole.
fn tall(b: &Broker) -> Value {
    let commands: Vec<Value> = (0..4)
        .map(|i| entry(&format!("echo {i} {}", "x".repeat(700)), &b.root(), 1))
        .collect();

    grant(&commands)
}

#[test]
fn a_dialog_never_shows_a_grant_that_it_would_cut_off() {
    let without_terminal = Broker::start();
    let failing_tmux = Broker::start_in_terminal(true);

    failing_tmux.tmux.set("new-session", "", 1);

    for b in [without_terminal, failing_tmux] {
        assert_eq!(b.exchange(&line(tall(&b))), reply(125, "", UNSHOWN));
        assert!(b.zenity.prompts().is_empty());
        assert!(b.log.logged(&format!(
            "{UNIT} no-terminal grant mode=away minutes=60 commands=4 jobs=0 reason=\"{REASON}\""
        )));
        b.grant(&[entry("true", &b.root(), 1)]);
        assert_eq!(b.zenity.prompts().len(), 1);
    }
}

#[test]
fn a_grant_without_a_display_is_undecided() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    });

    assert_eq!(
        b.exchange(&line(grant(&[entry("true", &b.root(), 1)]))),
        reply(125, "", UNSHOWN)
    );
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn a_terminal_gets_every_row_of_a_tall_grant() {
    let b = Broker::start_in_terminal(true);
    let request = tall(&b);
    let question = thread::scope(|s| {
        let granted = s.spawn(|| b.exchange(&line(request.clone())));
        let question = b.tmux.answer("allow");

        assert_eq!(granted.join().unwrap(), reply(0, GRANTED, ""));
        question
    });

    assert_eq!(question[2], "app: Claude approval ahead");

    for command in request["commands"].as_array().unwrap() {
        assert!(question[4].contains(&quoted(command["cmd"].as_str().unwrap())));
    }
}

#[test]
fn the_client_takes_a_grant_alone_and_on_one_line() {
    let b = Broker::start();
    let revoke = revoke().to_string();

    assert_eq!(
        b.host_grant("{\"grant\":\n\"revoke\"}"),
        run(125, "", "host-run: the grant must be a single line\n")
    );

    for more in [
        &["true"][..],
        &["--reason", REASON],
        &["--reason", REASON, "true"],
    ] {
        let out = Command::new(HOST_RUN)
            .args(["--grant", &revoke])
            .args(more)
            .env("CLAUDE_HOST_EXEC_SOCK", &b.sock)
            .output()
            .unwrap();

        assert_eq!(finished(out).0, 2);
    }

    assert!(b.log.lines().is_empty());
}
