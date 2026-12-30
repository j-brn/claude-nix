use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use test_support::WAIT;

use crate::fixture::{
    FAKE_UNUSED, Launch, READ_ONLY_TAIL, checked, fake, numbers, property, sibling,
};

// A helper killed after its parent died may stay a zombie until its new parent reaps it.
fn is_running(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, state)| !state.starts_with('Z'))
    })
}

#[test]
fn runs_claude_in_the_jail_with_both_helpers() {
    let f = Launch::new();
    let (home, repo, rt) = (f.home.display(), f.repo.display(), f.runtime.display());

    fs::create_dir_all(f.home.join(".config/git")).unwrap();

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();
    let unit = property(&argv, "--unit");
    let agent = format!("{rt}/claude-ssh/{unit}.sock");
    let host = format!("{rt}/claude-host-exec/{unit}.sock");
    let cache = format!("{home}/.cache/claude-jail");
    let writable = format!(
        "{home}/.claude {home}/.claude.json {} {home}/.local/share/extra",
        f.writable_binds(&[&f.repo])
    );

    assert!(unit.starts_with("claude-jail-"), "{unit}");
    assert_eq!(
        property(&argv, "BindPaths"),
        format!("{repo} {cache}:{home}/.cache {writable} {agent} {host}")
    );
    assert_eq!(
        property(&argv, "BindReadOnlyPaths"),
        format!(
            "/nix {} {} {home}/.config/git {READ_ONLY_TAIL}",
            f.read_only_binds(&[&f.repo]),
            f.paste_dir().display()
        )
    );
    assert_eq!(
        fs::metadata(f.runtime.join("claude-ssh")).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(property(&argv, "WorkingDirectory"), format!("{repo}/sub"));
    assert_eq!(property(&argv, "JAIL_PASSED"), "passed");
    assert_eq!(property(&argv, "JAIL_SET"), "1");
    assert_eq!(property(&argv, "SSH_AUTH_SOCK"), agent);
    assert_eq!(
        property(&argv, "CLAUDE_SSH_KNOWN_HOSTS"),
        f.base.join("known_hosts").display().to_string()
    );
    assert!(argv.contains(&"TemporaryFileSystem=/run:ro".into()));
    assert_eq!(property(&argv, "CLAUDE_HOST_EXEC_SOCK"), host);
    assert!(
        !argv
            .iter()
            .any(|arg| arg.starts_with("ANTHROPIC_BASE_URL="))
    );
    assert!(argv.ends_with(&["--resume".into(), "a b".into()]));

    let [extra, git] = [".local/share/extra", ".config/git"].map(|name| f.home.join(name));

    let mut checks = f.checks(&f.repo, &[&f.repo], &[&extra]);

    checks.push(format!("{}:{}", numbers(&git), git.display()));
    assert_eq!(checked(&argv), checks);
    assert!(f.home.join(".claude.json").is_file());
    assert!(f.home.join(".local/share/extra").is_dir());

    let helpers: Vec<String> = f.helpers().into_iter().map(|(_, argv)| argv).collect();

    assert_eq!(
        helpers,
        [
            format!(
                "-t claude-ssh-agent {} --zenity {} --tmux {} --prompt-timeout 60 --known-hosts \
                 {} --push-grant {rt}/claude-ssh/grants/{unit} --push-grant-owner confirm \
                 {agent} {} {unit} {repo}",
                sibling("ssh-filter"),
                f.base.join("zenity").display(),
                f.tmux.path().display(),
                f.base.join("known_hosts").display(),
                f.runtime.join("agent.sock").display(),
            ),
            format!(
                "-t claude-host-exec {} serve --zenity {} --tmux {} --prompt-timeout 60 --bash \
                 /store/bash {} {host} {unit} {repo} {repo} \
                 {cache} {writable} {agent}",
                sibling("host-exec"),
                f.base.join("zenity").display(),
                f.tmux.path().display(),
                f.job_options(),
            ),
        ]
    );
}

#[test]
fn binds_only_the_report_of_the_gateway_state() {
    let mut f = Launch::new();
    let report = f.home.join(".local/state/claude-gateway-report");

    f.config["gatewayReport"] = true.into();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();

    assert_eq!(
        property(&argv, "BindReadOnlyPaths"),
        format!(
            "/nix {} {} {} {READ_ONLY_TAIL}",
            f.read_only_binds(&[&f.repo]),
            report.display(),
            f.paste_dir().display()
        )
    );
    assert!(!property(&argv, "BindPaths").contains("claude-gateway"));
    assert!(checked(&argv).contains(&format!("{}:{}", numbers(&report), report.display())));

    assert_eq!(fs::metadata(&report).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn binds_the_directory_of_the_gh_proxy_read_only() {
    let mut f = Launch::new();
    let dir = f.home.join(".local/state/claude-gh");

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert!(!f.run_argv().join("\n").contains("claude-gh"));
    assert!(!dir.exists());

    f.config["gh"] = true.into();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();

    assert_eq!(
        property(&argv, "BindReadOnlyPaths"),
        format!(
            "/nix {} {} {} {READ_ONLY_TAIL}",
            f.read_only_binds(&[&f.repo]),
            dir.display(),
            f.paste_dir().display()
        )
    );
    assert!(!property(&argv, "BindPaths").contains("claude-gh"));
    assert!(checked(&argv).contains(&format!("{}:{}", numbers(&dir), dir.display())));
    assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn starts_without_a_report_directory_it_cannot_create() {
    let mut f = Launch::new();
    let state = f.home.join(".local/state");

    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("claude-gateway-report"), "").unwrap();
    f.config["gatewayReport"] = true.into();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert!(!property(&f.run_argv(), "BindReadOnlyPaths").contains("claude-gateway"));
    assert!(f.read("stderr").contains("claude-gateway-report"));
}

#[test]
fn starts_without_a_report_directory_that_is_a_symlink() {
    let mut f = Launch::new();
    let state = f.home.join(".local/state");

    fs::create_dir_all(state.join("claude-gateway/auth")).unwrap();
    symlink("claude-gateway/auth", state.join("claude-gateway-report")).unwrap();
    f.config["gatewayReport"] = true.into();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();

    assert!(!property(&argv, "BindReadOnlyPaths").contains("claude-gateway"));
    assert!(!checked(&argv).join("\n").contains("claude-gateway"));
    assert!(
        f.read("stderr")
            .contains("claude-gateway-report: is or passes through a symlink")
    );
}

#[test]
fn deletes_only_old_regular_files_from_the_paste_directory() {
    let f = Launch::new();
    let paste = f.paste_dir();
    let other = f.home.join("other");
    let write = |path: &Path, hours: u64| {
        let age = Duration::from_secs(hours * 60 * 60);

        File::create(path)
            .and_then(|file| file.set_modified(SystemTime::now() - age))
            .unwrap();
    };

    fs::create_dir_all(paste.join("sub")).unwrap();
    fs::create_dir(&other).unwrap();
    write(&paste.join("old.png"), 25);
    write(&paste.join(".tmp-old"), 25);
    write(&paste.join("recent.png"), 23);
    write(&paste.join("sub/old.png"), 25);
    write(&other.join("old.png"), 25);
    symlink(other.join("old.png"), paste.join("link")).unwrap();
    symlink(&other, paste.join("linked")).unwrap();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let mut left: Vec<_> = fs::read_dir(&paste)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();

    left.sort();
    assert_eq!(left, ["link", "linked", "recent.png", "sub"]);
    assert!(paste.join("sub/old.png").exists());
    assert!(other.join("old.png").exists());

    fs::remove_dir_all(&paste).unwrap();
    symlink(&other, &paste).unwrap();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert!(!property(&f.run_argv(), "BindReadOnlyPaths").contains("claude-paste"));
    assert!(other.join("old.png").exists());

    fs::remove_file(&paste).unwrap();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert_eq!(fs::metadata(&paste).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn passes_claude_arguments_through_verbatim() {
    for args in [
        vec!["--help"],
        vec!["-h"],
        vec!["--", "-p", "x"],
        vec!["net", "x"],
    ] {
        let mut f = Launch::new();

        f.args.clone_from(&args);

        assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

        let argv = f.run_argv();
        let setsid = f.base.join("setsid").display().to_string();
        let tail: Vec<String> = ["--", &setsid, "--ctty", "/store/claude"]
            .into_iter()
            .chain(args)
            .map(String::from)
            .collect();
        let list = checked(&argv);

        assert_eq!(
            list,
            f.checks(&f.repo, &[&f.repo], &[&f.home.join(".local/share/extra")])
        );
        assert!(argv.ends_with(&tail), "{argv:?}");
        assert_eq!(
            argv.len(),
            argv.iter().position(|arg| arg == "check").unwrap() + 1 + list.len() + tail.len()
        );
    }
}

#[test]
fn falls_back_to_the_current_directory_without_an_agent() {
    let mut f = Launch::new();

    fs::remove_dir_all(f.repo.join(".git")).unwrap();
    f.set("SSH_AUTH_SOCK", None);
    f.set("CLAUDE_HOST_EXEC", Some("off"));

    assert_eq!(
        f.run(),
        (
            Some(7),
            "Warning: Not in a git repository; assuming current directory\n\
             Warning: SSH_AUTH_SOCK is not a socket; the jail gets no SSH agent.\n"
                .into()
        )
    );

    let argv = f.run_argv();
    let sub = f.repo.join("sub");

    assert!(
        property(&argv, "BindPaths").starts_with(&format!("{} ", sub.display())),
        "{argv:?}"
    );
    assert_eq!(property(&argv, "SSH_AUTH_SOCK"), "");
    assert_eq!(property(&argv, "CLAUDE_HOST_EXEC_SOCK"), "");
    assert!(f.helpers().is_empty());
}

#[test]
fn refuses_when_a_helper_does_not_start() {
    let mut f = Launch::new();

    f.config["sshFilter"] = serde_json::json!(fake(&f.base, "broken-filter", FAKE_UNUSED));
    f.assert_refused(
        "Fatal: the SSH agent filter did not start; see journalctl --user -t claude-ssh-agent.\n",
    );
}

#[test]
fn removes_a_left_over_deny_marker_only_with_a_phrase_file() {
    for phrase in [false, true] {
        let mut f = Launch::new();

        f.config["systemctl"] = serde_json::json!(fake(
            &f.base,
            "leaving-systemctl",
            "#!/bin/sh\n\
             mkdir -p \"$XDG_RUNTIME_DIR/claude-prompt\"\n\
             cd \"$XDG_RUNTIME_DIR/claude-prompt\" && touch claude-jail-$PPID.unlock-denied other.unlock-denied\n",
        ));
        f.config["sshFilter"] = serde_json::json!(fake(
            &f.base,
            "listing-filter",
            "#!/bin/sh\nls \"$XDG_RUNTIME_DIR/claude-prompt\" > '@base@/markers'\nexit 1\n",
        ));

        if phrase {
            f.config["unlockPhraseFile"] = serde_json::json!(f.home.join(".config/phrase"));
        }

        f.assert_refused(
            "Fatal: the SSH agent filter did not start; see journalctl --user -t \
             claude-ssh-agent.\n",
        );

        let markers = f.read("markers");

        assert!(markers.ends_with("other.unlock-denied\n"), "{markers}");
        assert_eq!(
            markers.lines().count(),
            if phrase { 1 } else { 2 },
            "{markers}"
        );
    }
}

#[test]
fn refuses_when_a_helper_hangs_past_the_default_timeout() {
    let mut f = Launch::new();

    f.config.as_object_mut().unwrap().remove("helperTimeout");
    f.config["sshFilter"] = serde_json::json!(fake(
        &f.base,
        "hanging-filter",
        "#!/bin/sh\nexec sleep 600\n"
    ));

    let started = Instant::now();

    f.assert_refused(
        "Fatal: the SSH agent filter did not start; see journalctl --user -t claude-ssh-agent.\n",
    );
    assert!(started.elapsed() >= Duration::from_secs(5));
}

#[test]
fn refuses_without_the_egress_filter() {
    for unit in ["claude-egress", "claude-onlink"] {
        let f = Launch::new();

        f.touch(&format!("down-{unit}"));
        f.assert_refused(&format!(
            "Fatal: {unit} is not active; the jail's egress would be unfiltered.\n"
        ));
    }
}

#[test]
fn helpers_die_with_the_launcher() {
    let f = Launch::new();

    f.touch("hang");

    let mut launcher = f.start();

    assert!(
        test_support::wait_until(|| !f.read("run.pid").is_empty(), WAIT),
        "no systemd-run"
    );

    let helpers = f.helpers();

    assert_eq!(helpers.len(), 2, "{helpers:?}");
    assert!(helpers.iter().all(|&(pid, _)| is_running(pid)));
    launcher.kill().unwrap();
    launcher.wait().unwrap();

    for (pid, _) in helpers {
        assert!(
            test_support::wait_until(|| !is_running(pid), WAIT),
            "no helper exit"
        );
    }
}
