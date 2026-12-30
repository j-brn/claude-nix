use std::fs::{self, File};

use nix::fcntl::{Flock, FlockArg};
use test_support::wait_until;

use crate::fixture::{Launch, exit, fake, property};

/// A launch as `role`, whose task is `t` unless the role is empty.
fn session(role: &str) -> Launch {
    let mut f = Launch::new();

    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some(role));

    if role == "meta" {
        f.cwd = f.task.join("t");
    } else {
        f.cwd = f.repo.clone();
    }

    if role == "child" {
        let read_only = format!("{}:{}", f.other.display(), f.task.join("t").display());

        f.set("CLAUDE_BIND_RO", Some(&read_only));
    }

    f
}

#[test]
fn a_task_shares_one_grant_that_only_its_child_sessions_do_not_own() {
    for fetch in ["prompt", "relay"] {
        for role in ["", "meta", "child"] {
            let mut f = session(role);
            let grants = f.runtime.join("claude-ssh/grants");

            f.set("CLAUDE_SSH_FETCH", Some(fetch));
            f.set("CLAUDE_TASK_DIR", Some("/stale"));
            grant(&f);

            let case = format!("{fetch}, {role:?}");

            assert_eq!(f.run().0, Some(7), "{case}: {}", f.read("stderr"));

            let argv = f.run_argv();
            let scope = if role.is_empty() {
                property(&argv, "--unit")
            } else {
                "t"
            };
            let owner = if role == "child" {
                ""
            } else {
                "--push-grant-owner "
            };
            let next = if fetch == "relay" {
                "--relay "
            } else if role == "child" {
                "auto "
            } else {
                "confirm "
            };
            let helpers = f.read("cat.log");

            assert!(
                helpers.contains(&format!(
                    " --push-grant {}/{scope} {owner}{next}",
                    grants.display()
                )),
                "{case}: {helpers}"
            );
            assert_eq!(grants.join("t").exists(), role != "meta", "{case}");
            assert!(!argv.join("\n").contains("/grants"), "{case}: {argv:?}");
        }
    }
}

#[test]
fn refuses_a_child_without_exactly_one_task_directory() {
    let mut f = session("child");
    let [task, second, out] = ["t", "u", "t.out"].map(|name| f.task.join(name));

    fs::create_dir(&second).unwrap();
    f.set("CLAUDE_TASK_DIR", task.to_str());

    for read_only in [
        String::new(),
        out.display().to_string(),
        format!("{}:{}", task.display(), second.display()),
    ] {
        f.set("CLAUDE_BIND_RO", Some(&read_only));
        f.assert_refused(
            "Fatal: CLAUDE_BIND_RO must list exactly one task directory for a child session.\n",
        );
        assert!(f.helpers().is_empty(), "{:?}", f.helpers());
    }
}

#[test]
fn nothing_overrides_the_variable_of_the_agent_mode() {
    for mode in ["confirm", "auto", "off"] {
        let mut f = Launch::new();

        f.config["passEnv"] = serde_json::json!(["CLAUDE_SSH_AGENT_MODE"]);
        f.config["env"] = serde_json::json!({ "CLAUDE_SSH_AGENT_MODE": "env" });
        f.config["presets"]["anthropic"]["env"] =
            serde_json::json!({ "CLAUDE_SSH_AGENT_MODE": "preset" });
        f.set("CLAUDE_SSH_AGENT_MODE", Some("passed"));
        f.set("CLAUDE_SSH_AGENT", Some(mode));

        assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

        // systemd-run keeps the last -E.
        let argv = f.run_argv();
        let last = argv
            .iter()
            .rfind(|arg| arg.starts_with("CLAUDE_SSH_AGENT_MODE="));

        assert_eq!(last, Some(&format!("CLAUDE_SSH_AGENT_MODE={mode}")));
    }
}

/// The lock file of the approved pushes, whose directory now also holds some for the task `t`.
fn grant(f: &Launch) -> File {
    let grants = f.runtime.join("claude-ssh/grants");

    assert!(host_service::private_dir(&f.runtime.join("claude-ssh")));
    assert!(host_service::private_dir(&grants));
    fs::write(grants.join("t"), "").unwrap();

    File::create(grants.join(".lock")).unwrap()
}

#[test]
fn an_owner_without_a_filter_removes_the_grant_of_its_scope() {
    let off: [fn(&mut Launch); 2] = [
        |f| f.set("CLAUDE_SSH_AGENT", Some("off")),
        |f| f.set("SSH_AUTH_SOCK", None),
    ];

    for turn_off in off {
        for role in ["", "meta", "child"] {
            let mut f = session(role);

            turn_off(&mut f);
            grant(&f);

            assert_eq!(f.run().0, Some(7), "{role:?}: {}", f.read("stderr"));
            assert!(f.helpers().is_empty(), "{:?}", f.helpers());
            assert_eq!(
                f.runtime.join("claude-ssh/grants/t").exists(),
                role != "meta",
                "{role:?}"
            );
        }
    }

    let mut f = session("");

    grant(&f);
    f.set("CLAUDE_SSH_AGENT", Some("off"));
    // The scope of a plain session holds the pid of the launcher, which runs this before.
    f.config["systemctl"] = serde_json::json!(fake(
        &f.base,
        "leaving-systemctl",
        "#!/bin/sh\n\
         case \"$*\" in *claude-egress*) touch \"$XDG_RUNTIME_DIR/claude-ssh/grants/claude-jail-$PPID\" '@base@/left' ;; esac\n\
         exec '@base@/systemctl' \"$@\"\n",
    ));

    assert_eq!(f.run().0, Some(7), "{}", f.read("stderr"));
    assert!(f.base.join("left").exists());

    let unit = property(&f.run_argv(), "--unit").to_owned();

    assert!(!f.runtime.join("claude-ssh/grants").join(unit).exists());
}

#[test]
fn an_owner_without_a_filter_waits_for_the_lock_of_the_grants() {
    let mut f = session("meta");

    f.set("CLAUDE_SSH_AGENT", Some("off"));

    let lock = Flock::lock(grant(&f), FlockArg::LockExclusive).unwrap();
    let file = f.runtime.join("claude-ssh/grants/t");
    let mut launcher = f.start();

    assert!(!wait_until(
        || !file.exists() || launcher.try_wait().unwrap().is_some(),
        1
    ));
    // As a filter does that counts a push.
    fs::write(file.with_file_name(".unfinished"), "").unwrap();
    fs::rename(file.with_file_name(".unfinished"), &file).unwrap();
    drop(lock);

    assert_eq!(exit(&mut launcher).code(), Some(7), "{}", f.read("stderr"));
    assert!(!file.exists());
}
