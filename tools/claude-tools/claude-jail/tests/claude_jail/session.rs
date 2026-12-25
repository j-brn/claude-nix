use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process;

use crate::fixture::{Launch, NOT_A_REPOSITORY, exit, fake, property};

// The kernel gives out no pid this high.
const DEAD: &str = "claude-jail-4194304";
const OUTLIVED: &str = "claude-jail-4194305";

fn records(f: &Launch) -> PathBuf {
    let dir = f.runtime.join("claude-session");

    assert!(host_service::private_dir(&dir));

    dir
}

fn assert_recorded(f: &Launch, root: &Path) {
    assert_eq!(f.run().0, Some(7), "{}", f.read("stderr"));

    let argv = f.run_argv();
    let name = format!("{}.service", property(&argv, "--unit"));
    let dir = f.runtime.join("claude-session");
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;

    // The fake systemd-run copied what was there when it was called.
    assert_eq!(f.read(&name), root.to_str().unwrap());
    assert_eq!((mode(&dir), mode(&dir.join(&name))), (0o700, 0o600));
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn records_the_root_before_the_unit_starts() {
    let f = Launch::new();

    assert_recorded(&f, &f.repo);

    let f = Launch::new();
    let git = f.repo.join(".git");

    fs::remove_dir_all(&git).unwrap();
    fs::write(&git, "gitdir: /nonexistent\n").unwrap();
    assert_recorded(&f, &f.repo);

    for role in ["child", "meta"] {
        let mut f = Launch::new();

        f.cwd = if role == "meta" {
            f.task.join("t")
        } else {
            f.repo.clone()
        };
        f.set("CLAUDE_HOST_EXEC", Some("off"));
        f.set("CLAUDE_TASK_ROLE", Some(role));
        assert_recorded(&f, &f.cwd);
    }
}

#[test]
fn removes_only_records_of_ended_sessions() {
    let f = Launch::new();
    let dir = records(&f);
    let live = format!("claude-jail-{}.service", process::id());
    let kept = [&live, &format!("{OUTLIVED}.service"), "other"].map(|name| dir.join(name));
    let removed = ["service", "tmp"].map(|end| dir.join(format!("{DEAD}.{end}")));

    for path in kept.iter().chain(&removed) {
        fs::write(path, "/repo").unwrap();
    }

    fs::write(f.base.join("active-units"), format!("{OUTLIVED}.service")).unwrap();

    assert_eq!(f.run().0, Some(7), "{}", f.read("stderr"));
    assert!(kept.iter().all(|path| path.exists()), "{kept:?}");
    assert!(removed.iter().all(|path| !path.exists()), "{removed:?}");
}

#[test]
fn replaces_what_an_earlier_launcher_with_its_pid_left() {
    let mut f = Launch::new();

    records(&f);
    f.config["systemctl"] = serde_json::json!(fake(
        &f.base,
        "leaving-systemctl",
        "#!/bin/sh\n\
         case \"$*\" in *ActiveState*) echo old > \"$XDG_RUNTIME_DIR/claude-session/claude-jail-$PPID.tmp\" ;; esac\n\
         exec '@base@/systemctl' \"$@\"\n",
    ));
    assert_recorded(&f, &f.repo);
}

#[test]
fn refuses_when_the_record_cannot_be_written() {
    let f = Launch::new();
    let dir = records(&f);

    fs::set_permissions(&dir, PermissionsExt::from_mode(0o755)).unwrap();
    f.assert_refused(&format!(
        "Fatal: {dir:?} is not a directory of yours that only you can access; fix it, then \
         launch again.\n"
    ));

    fs::set_permissions(&dir, PermissionsExt::from_mode(0o500)).unwrap();

    let mut launcher = f.start();
    let file = dir.join(format!("claude-jail-{}.service", launcher.id()));

    assert_eq!(exit(&mut launcher).code(), Some(2), "{}", f.read("stderr"));
    assert_eq!(
        f.read("stdout"),
        format!(
            "Fatal: cannot write the session record {file:?}: Permission denied (os error 13).\n"
        )
    );
    assert!(f.run_argv().is_empty());
}

#[test]
fn refuses_unless_its_unit_is_inactive() {
    for (name, text) in [("active-units", "claude-jail-*"), ("down-show", "")] {
        let f = Launch::new();

        fs::write(f.base.join(name), text).unwrap();

        let mut launcher = f.start();
        let unit = format!("claude-jail-{}.service", launcher.id());

        assert_eq!(exit(&mut launcher).code(), Some(2), "{}", f.read("stderr"));
        assert_eq!(
            f.read("stdout"),
            format!(
                "Fatal: cannot tell that {unit} is inactive, so an earlier session may still run \
                 in it; launch again.\n"
            )
        );
        assert!(f.run_argv().is_empty());
        assert_eq!(fs::read_dir(records(&f)).unwrap().count(), 0);
    }
}

#[test]
fn refuses_a_root_that_overlaps_the_records() {
    for below in ["", "claude-session", "claude-session/sub"] {
        let mut f = Launch::new();
        let dir = records(&f);
        let root = f.runtime.join(below);

        fs::create_dir_all(&root).unwrap();
        f.cwd = fs::canonicalize(root).unwrap();
        f.set("CLAUDE_SSH_AGENT", Some("off"));
        f.set("CLAUDE_HOST_EXEC", Some("off"));
        f.assert_refused(&format!(
            "{NOT_A_REPOSITORY}Fatal: refusing to launch from {:?}, since it is, contains or lies \
             below the directory of the session records {dir:?}.\n",
            f.cwd
        ));
    }
}
