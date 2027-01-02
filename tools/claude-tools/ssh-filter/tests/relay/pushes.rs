use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, Output, Stdio};
use std::time::Duration;
use std::{fs, thread};

use test_support::{bash, install_executable, wait_until};

use crate::fixture::{
    GRANT, READ, Relay, UNIT, V2, alive, granting, granting_in, host_argv, open_fds, write_grant,
};

const OLD: &str = "1f0c3a5b7d9e1f0c3a5b7d9e1f0c3a5b7d9e1f0c";
const NEW: &str = "abcdef0123456789abcdef0123456789abcdef01";
const ZERO: &str = "0000000000000000000000000000000000000000";
const CAPABILITIES: &str =
    "\0 report-status-v2 side-band-64k quiet object-format=sha1 agent=git/2.56.1-Linux";
const HOST: &str = "git@git.example.com";
const PUSH: &str = "git-receive-pack 'o/r.git'";
const GONE: &str = "the grant is unreadable: No such file or directory (os error 2)";
const REFUSED: &[u8] = b"away: not approved; /back ends this\n";

// Copies its stdin to the file `input`, unless told to leave it unread or to end at once.
const PUSH_SSH: &str = r#"#!@bash@
LC_ALL=C
printf '%s\0' "$@" > '@base@/args'
while IFS= read -r -d '' var; do printf '%s\0' "$var"; done < /proc/$$/environ > '@base@/env'
echo $$ > '@base@/pid'
if [[ -e '@base@/ends' ]]; then exit 9; fi
if [[ -e '@base@/stuck' ]]; then kill -STOP $$; fi
while IFS= read -r -d '' part; do printf '%s\0' "$part"; done > '@base@/input'
printf '%s' "$part" >> '@base@/input'
printf 'out'
printf 'err' >&2
exit 3
"#;

fn with_push_ssh(f: Relay) -> Relay {
    install_executable(
        &f.base.join("ssh"),
        &PUSH_SSH
            .replace("@bash@", &bash().to_string_lossy())
            .replace("@base@", &f.base.to_string_lossy()),
    );
    f
}

fn granted(left: u32) -> Relay {
    with_push_ssh(Relay::owner_with_grant(&granting(&format!(
        "git.example.com o/r.git main {left}"
    ))))
}

fn attended(entries: &str) -> Relay {
    with_push_ssh(Relay::owner_with_grant(&granting_in("attended", entries)))
}

fn packet(line: &str) -> String {
    format!("{:04x}{line}", line.len() + 4)
}

fn command(old: &str, new: &str, name: &str) -> String {
    packet(&format!("{old} {new} {name}{CAPABILITIES}"))
}

fn update() -> String {
    command(OLD, NEW, "refs/heads/main") + "0000"
}

fn start(f: &Relay) -> Child {
    f.client(&[HOST, PUSH], None).spawn().unwrap()
}

fn push(f: &Relay, args: &[&str], sent: &[u8]) -> Output {
    let mut child = f.client(args, None).spawn().unwrap();

    // A refused push may end before it is read.
    let _ = child.stdin.take().unwrap().write_all(sent);

    child.wait_with_output().unwrap()
}

fn left(f: &Relay) -> String {
    let grant = f.grant().unwrap();

    grant.trim_end().rsplit(' ').next().unwrap().to_owned()
}

fn threads(f: &Relay) -> usize {
    let id = f.server.child.id();

    fs::read_dir(format!("/proc/{id}/task")).unwrap().count()
}

#[test]
fn granted_push_is_counted_and_reaches_ssh_whole() {
    let f = granted(2);
    // More than a pipe holds.
    let sent = [update().into_bytes(), b"PACK\0\n\xff".repeat(100_000)].concat();
    let mut client = f.client(&["-o", "SendEnv=GIT_PROTOCOL", HOST, PUSH], Some(V2));
    let mut child = client.spawn().unwrap();

    child.stdin.take().unwrap().write_all(&sent).unwrap();

    let out = child.wait_with_output().unwrap();

    assert_eq!(out.status.code(), Some(3));
    assert_eq!((&*out.stdout, &*out.stderr), (&b"out"[..], &b"err"[..]));
    assert!(fs::read(f.base.join("input")).unwrap() == sent);
    assert_eq!(f.ssh_args(), host_argv(&[], HOST, PUSH));
    assert_eq!(
        f.file("env"),
        [format!("SSH_AUTH_SOCK={}", f.upstream.display())]
    );
    assert_eq!(left(&f), "1");
    assert!(f.log.last_log(&format!(
        "{UNIT} push git.example.com:22 o/r.git main {OLD} {NEW} allowed"
    )));
    assert!(f.log.logged(&format!(
        "{UNIT} push-login git.example.com:22 o/r.git allowed"
    )));
    assert!(f.file("fallback-args").is_empty());
}

#[test]
fn dry_run_passes_without_a_push_left_and_is_not_counted() {
    for count in [1, 0] {
        let f = granted(count);
        let mut child = start(&f);
        let mut stdin = child.stdin.take().unwrap();

        // Held open, so ssh sees the end of its input only from the relay.
        stdin.write_all(b"0000more").unwrap();

        let mut out = Vec::new();

        child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(3));
        assert_eq!(fs::read(f.base.join("input")).unwrap(), b"0000");
        assert_eq!(left(&f), count.to_string());
    }
}

#[test]
fn push_that_was_not_approved_is_refused_and_not_counted() {
    let f = granted(1);
    let grant = f.grant();
    let main = "refs/heads/main";
    let second = packet(&format!("{OLD} {NEW} refs/heads/next"));

    for sent in [
        command(OLD, NEW, "refs/heads/next") + "0000",
        command(OLD, NEW, "refs/tags/v1") + "0000",
        command(OLD, ZERO, main) + "0000",
        command(ZERO, NEW, main) + "0000",
        command(OLD, NEW, main) + &second + "0000",
        packet(&format!("{OLD} {NEW} {main}{CAPABILITIES} push-options")) + "0000",
        packet(&format!("shallow {OLD}")) + &update(),
        command(&OLD.replace('f', "g"), NEW, main) + "0000",
        packet(&format!("{OLD} {NEW} {main}\0agent={}", "a".repeat(2000))) + "0000",
    ] {
        let out = push(&f, &[HOST, PUSH], sent.as_bytes());

        assert_eq!(out.status.code(), Some(1), "{sent}");
        assert_eq!(out.stderr, REFUSED, "{sent}");
        assert_eq!(f.grant(), grant);
        assert!(
            fs::read(f.base.join("input"))
                .unwrap_or_default()
                .is_empty()
        );
        assert!(
            wait_until(
                || f.log.lines().last().is_some_and(|l| l.ends_with(" away")),
                10
            ),
            "{sent}"
        );
    }

    assert!(f.file("fallback-args").is_empty());

    let spent = granted(0);
    let out = push(&spent, &[HOST, PUSH], update().as_bytes());

    assert_eq!((out.status.code(), &*out.stderr), (Some(1), REFUSED));
    assert!(spent.log.last_log(&format!(
        "{UNIT} push git.example.com:22 o/r.git main {OLD} {NEW}: no push left for this branch away"
    )));
}

#[test]
fn whatever_the_relay_would_decline_is_refused_without_ssh_under_a_grant() {
    let f = granted(1);
    let refuse = |args: &[&str]| {
        let out = push(&f, args, update().as_bytes());

        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(out.stderr, REFUSED, "{args:?}");
    };

    for args in [
        &["-p", "222", HOST, PUSH][..],
        &[HOST, "git-receive-pack '/o/r.git'"],
        &["git@unlisted.example.com", PUSH],
        // Without protocol 2.
        &[HOST, READ],
        &["root@git.example.com", "id"],
        &[],
    ] {
        refuse(args);
    }

    let null = f
        .client(&[HOST, PUSH], None)
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert_eq!(null.stderr, REFUSED);

    let entry = "git.example.com o/r.git main 1";

    for grant in [
        format!("1 away\n{entry}\n"),
        granting(entry).replace(" away", ""),
        format!("x attended\n{entry}\n"),
        String::new(),
    ] {
        write_grant(&f.base.join(GRANT), &grant);
        refuse(&[HOST, PUSH]);
        assert_eq!(f.grant().unwrap(), grant);
    }

    assert!(f.ssh_args().is_empty());
    assert!(f.file("fallback-args").is_empty());
}

#[test]
fn without_a_grant_file_a_push_takes_the_ssh_on_path() {
    let f = with_push_ssh(Relay::with_grant(true, ""));

    assert_eq!(push(&f, &[HOST, PUSH], b"").status.code(), Some(7));
    assert_eq!(f.file("fallback-args"), [HOST, PUSH]);
    assert!(f.log.last_log(&format!(
        "{UNIT} relay {HOST} git-receive-pack_'o/r.git' refused"
    )));
    assert!(f.ssh_args().is_empty());
}

#[test]
fn attended_grant_without_a_push_left_for_the_repository_takes_the_ssh_on_path() {
    let live = granting_in("attended", "git.example.com o/r.git main 1");

    for (grant, args) in [
        (live.clone(), [HOST, "git-receive-pack 'o/x.git'"]),
        (live.clone(), ["root@git.example.com", "id"]),
        (live.replace("main 1", "main 0"), [HOST, PUSH]),
        (
            "1 attended\ngit.example.com o/r.git main 1\n".into(),
            [HOST, PUSH],
        ),
    ] {
        let f = with_push_ssh(Relay::owner_with_grant(&grant));

        assert_eq!(push(&f, &args, b"").status.code(), Some(7), "{grant}");
        assert_eq!(f.file("fallback-args"), args);
        assert!(f.ssh_args().is_empty());
        assert_eq!(f.grant().unwrap(), grant);
    }
}

#[test]
fn attended_push_that_was_not_approved_says_how_to_ask_and_is_not_counted() {
    let f = attended("git.example.com o/r.git main 1\ngit.example.com o/r.git x new");
    let grant = f.grant();
    let none = "no push left for this branch";
    let not_plain = "not a plain update of a branch";

    for (old, new, name, reason) in [
        (OLD, NEW, "refs/heads/next", none),
        (OLD, NEW, "refs/heads/x", none),
        (
            ZERO,
            NEW,
            "refs/heads/main",
            "no push left that creates this branch",
        ),
        (ZERO, NEW, "refs/tags/v1", not_plain),
        (OLD, ZERO, "refs/heads/x", not_plain),
    ] {
        let sent = command(old, new, name) + "0000";
        let out = push(&f, &[HOST, PUSH], sent.as_bytes());
        let said = String::from_utf8(out.stderr).unwrap();

        assert_eq!(out.status.code(), Some(1), "{name}");
        assert!(
            said.starts_with("not approved ahead: ")
                && said.ends_with(&format!(
                    "{reason}; repeat with CLAUDE_SSH_FETCH_SOCK= to ask the user\n"
                )),
            "{said}"
        );
        assert_eq!(f.grant(), grant);
        assert!(
            fs::read(f.base.join("input"))
                .unwrap_or_default()
                .is_empty()
        );
    }

    assert!(f.file("fallback-args").is_empty());
    assert!(f.log.last_log(&format!(
        "{UNIT} push git.example.com:22 o/r.git {not_plain} refused"
    )));
}

#[test]
fn push_with_an_empty_relay_variable_takes_the_ssh_on_path_although_it_is_approved() {
    let f = attended("git.example.com o/r.git main 1");
    let out = f
        .client(&[HOST, PUSH], None)
        .env("CLAUDE_SSH_FETCH_SOCK", "")
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(7));
    assert_eq!(f.file("fallback-args"), [HOST, PUSH]);
    assert_eq!(left(&f), "1");
}

#[test]
fn reads_are_served_under_a_grant() {
    let f = Relay::owner_with_grant("expired");
    let out = f.run(&mut f.client(&[HOST, READ], Some(V2)));

    assert_eq!(out.status.code(), Some(3));
    assert_eq!(out.stdout, b"out:hello\n");
}

#[test]
fn stalled_push_blocks_no_other_push_and_ends_at_a_revoke() {
    let f = granted(2);
    let sent = update();
    // Another jail of the task, with a filter of its own.
    let sibling = with_push_ssh(Relay::spawn(true, false, |command, _| {
        command.arg("--push-grant").arg(f.base.join(GRANT));
    }));
    let mut stalled = start(&sibling);
    let mut stdin = stalled.stdin.take().unwrap();
    let ssh = sibling.ssh_pid();

    stdin.write_all(&sent.as_bytes()[..50]).unwrap();
    assert_eq!(
        push(&f, &[HOST, PUSH], sent.as_bytes()).status.code(),
        Some(3)
    );
    assert_eq!(left(&f), "1");
    assert_eq!(f.control(&["revoke"]).status.code(), Some(0));
    assert_eq!(f.grant(), None);

    let out = stalled.wait_with_output().unwrap();

    assert_eq!((out.status.code(), &*out.stderr), (Some(1), REFUSED));
    assert!(!alive(ssh));
    assert!(sibling.log.last_log(&format!(
        "{UNIT} push git.example.com:22 o/r.git {GONE} away"
    )));
}

#[test]
fn push_in_flight_ends_with_its_grant_at_every_stage() {
    let commands = update();
    let started = commands.clone() + "PACK";

    // The last one holds back no input, only its ssh does not end.
    for (sent, stuck) in [
        ("", false),
        (&commands[..50], false),
        (&started, false),
        (&started, true),
    ] {
        for expires in [false, true] {
            let f = granted(1);

            if stuck {
                fs::write(f.base.join("stuck"), "").unwrap();
            }

            let mut child = start(&f);
            let mut stdin = child.stdin.take();
            let ssh = f.ssh_pid();

            stdin.as_mut().unwrap().write_all(sent.as_bytes()).unwrap();

            if stuck {
                stdin = None;
            }

            if sent == started {
                assert!(wait_until(|| left(&f) == "0", 10));
            }

            if expires {
                // Renamed into place, so that the relay never reads half of it.
                let expired = f.base.join("grants/expired");

                write_grant(&expired, "1 away\ngit.example.com o/r.git main 1\n");
                fs::rename(expired, f.base.join(GRANT)).unwrap();
            } else {
                assert_eq!(f.control(&["revoke"]).status.code(), Some(0));
            }

            let out = child.wait_with_output().unwrap();

            assert_eq!(
                (out.status.code(), &*out.stderr),
                (Some(1), REFUSED),
                "{sent:?} {stuck} {expires}"
            );
            assert!(!alive(ssh));

            let reason = if expires {
                "the grant has expired"
            } else {
                GONE
            };

            assert!(f.log.logged(&format!(
                "{UNIT} push git.example.com:22 o/r.git {reason} away"
            )));
            drop(stdin);
        }
    }
}

#[test]
fn attended_push_in_flight_ends_with_the_message_of_the_mode_that_holds_then() {
    let not_ahead =
        format!("not approved ahead: {GONE}; repeat with CLAUDE_SSH_FETCH_SOCK= to ask the user\n");

    for (request, said, logged) in [
        (
            &["revoke"][..],
            not_ahead.as_bytes(),
            format!("{GONE} refused"),
        ),
        (
            &["away", "30"],
            REFUSED,
            "the grant does not name the repository away".into(),
        ),
    ] {
        let f = attended("git.example.com o/r.git main 1");
        let mut child = start(&f);
        let mut stdin = child.stdin.take().unwrap();
        let ssh = f.ssh_pid();

        stdin.write_all(update().as_bytes()).unwrap();
        assert!(wait_until(|| left(&f) == "0", 10));
        assert_eq!(f.control(request).status.code(), Some(0));

        let out = child.wait_with_output().unwrap();

        assert_eq!(out.status.code(), Some(1), "{request:?}");
        assert_eq!(out.stderr, said, "{request:?}");
        assert!(!alive(ssh));
        assert!(
            f.log
                .logged(&format!("{UNIT} push git.example.com:22 o/r.git {logged}"))
        );
    }
}

#[test]
fn push_that_stalls_goes_on_after_it_spent_the_last_one() {
    for (mode, pushes, old) in [
        ("away", "1", OLD),
        ("attended", "1", OLD),
        ("attended", "new", ZERO),
    ] {
        let entry = format!("git.example.com o/r.git main {pushes}");
        let f = with_push_ssh(Relay::owner_with_grant(&granting_in(mode, &entry)));
        let commands = command(old, NEW, "refs/heads/main") + "0000";
        let mut child = start(&f);
        let mut stdin = child.stdin.take().unwrap();

        stdin.write_all(commands.as_bytes()).unwrap();
        assert!(wait_until(|| left(&f) == "0", 10));
        // Longer than the relay goes without a look at the grant.
        thread::sleep(Duration::from_secs(1));
        stdin.write_all(b"PACK").unwrap();
        drop(stdin);

        assert_eq!(child.wait_with_output().unwrap().status.code(), Some(3));
        assert_eq!(
            fs::read(f.base.join("input")).unwrap(),
            (commands + "PACK").as_bytes()
        );
    }
}

#[test]
fn client_that_leaves_ends_ssh_and_frees_the_thread_and_descriptors() {
    let f = granted(3);
    let before = (open_fds(f.server.child.id()), threads(&f));
    // Held, so that neither pipe ends when the client does.
    let mut held = Vec::new();

    for (stuck, sent) in [
        (false, Vec::new()),
        (false, b"00".to_vec()),
        (false, update().into_bytes()),
        (true, [update().into_bytes(), vec![b'x'; 60_000]].concat()),
        (true, [update().into_bytes(), vec![b'x'; 200_000]].concat()),
    ] {
        if stuck {
            fs::write(f.base.join("stuck"), "").unwrap();
        }

        let _ = fs::remove_file(f.base.join("pid"));
        let (reader, mut writer) = io::pipe().unwrap();
        let mut client = f
            .client(&[HOST, PUSH], None)
            .stdin(reader.try_clone().unwrap())
            .spawn()
            .unwrap();
        let ssh = f.ssh_pid();
        let counted = f.grant();

        held.push((reader, writer.try_clone().unwrap()));
        thread::spawn(move || {
            // The relay stops reading once the client has left.
            let _ = writer.write_all(&sent);
        });

        if stuck {
            assert!(wait_until(|| f.grant() != counted, 10));
        }

        client.kill().unwrap();
        client.wait().unwrap();
        assert!(wait_until(|| !alive(ssh), 10), "{stuck}");
    }

    let now = || (open_fds(f.server.child.id()), threads(&f));

    assert!(wait_until(|| now() == before, 10), "{:?} {before:?}", now());
}

#[test]
fn ssh_that_ends_first_ends_the_push() {
    let f = granted(1);

    fs::write(f.base.join("ends"), "").unwrap();

    let mut child = start(&f);
    let _stdin = child.stdin.take();

    assert_eq!(child.wait().unwrap().code(), Some(9));
    assert_eq!(left(&f), "1");
}

#[test]
fn git_that_gives_up_before_its_commands_is_not_told_of_a_refusal() {
    let f = granted(1);
    let out = push(&f, &[HOST, PUSH], b"");

    assert_eq!((out.status.code(), &*out.stderr), (Some(3), &b"err"[..]));
    assert!(fs::read(f.base.join("input")).unwrap().is_empty());
    assert_eq!(left(&f), "1");
}

#[test]
fn stdin_shared_with_the_jail_stays_blocking() {
    let f = granted(1);
    let (reader, _writer) = io::pipe().unwrap();
    let mut child = f
        .client(&[HOST, PUSH], None)
        .stdin(reader.try_clone().unwrap())
        .spawn()
        .unwrap();

    f.ssh_pid();

    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", reader.as_raw_fd())).unwrap();
    let flags = info
        .lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .unwrap();

    // O_NONBLOCK.
    assert_eq!(
        u32::from_str_radix(flags.trim(), 8).unwrap() & 0o4000,
        0,
        "{info}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
