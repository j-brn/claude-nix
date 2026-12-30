use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr;

use nix::libc;
use nix::sched::CloneFlags;
use nix::unistd::{getegid, geteuid};

use crate::fixture::{CLAUDE_JAIL, enter, identity_maps, no_userns_mounts, numbers, scratch};

fn check(args: &[&str], ran: &Path) -> (Option<i32>, String, String) {
    let output = Command::new(CLAUDE_JAIL)
        .arg("check")
        .args(args)
        .args(["--", "sh", "-c", "touch \"$0\"; exit 3"])
        .arg(ran)
        .output()
        .unwrap();

    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn assert_check_refused(path: &Path, numbers: &str) {
    let ran = scratch().join("ran");

    assert_eq!(
        check(&[&format!("{numbers}:{}", path.display())], &ran),
        (
            Some(2),
            format!(
                "Fatal: the jail's mount at {path:?} is not what the launcher checked; the path \
                 was replaced during the launch.\n"
            ),
            String::new()
        )
    );
    assert!(!ran.exists());
}

#[test]
fn check_runs_the_command_when_the_mount_matches() {
    if no_userns_mounts() {
        return;
    }

    let ran = scratch().join("ran");
    let proc = format!("{}:/proc", numbers(Path::new("/proc")));
    let pts = format!("{}:/dev/pts", numbers(Path::new("/dev/pts")));

    assert_eq!(
        check(&[&proc, &pts], &ran),
        (Some(3), String::new(), String::new())
    );
    assert!(ran.exists());
}

#[test]
fn check_keeps_the_library_path_for_the_command() {
    if no_userns_mounts() {
        return;
    }

    let output = Command::new(CLAUDE_JAIL)
        .args(["check", "--", "sh", "-c", "echo \"$LD_LIBRARY_PATH\""])
        .env("LD_LIBRARY_PATH", "/none")
        .output()
        .unwrap();

    assert_eq!(output.stdout, b"/none\n", "{output:?}");
}

#[test]
fn check_gives_the_command_its_own_devpts_without_capabilities() {
    if no_userns_mounts() {
        return;
    }

    let output = Command::new(CLAUDE_JAIL)
        .args(["check", "--", "sh", "-c"])
        .arg(
            "stat -c %d /dev/pts; ls -A /dev/pts; exec 3<>/dev/ptmx; ls -A /dev/pts; id -u; \
             id -g; grep -E '^Cap(Prm|Eff)' /proc/self/status",
        )
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (dev, rest) = stdout.split_once('\n').unwrap_or_default();

    assert_eq!(
        (
            output.status.code(),
            rest,
            String::from_utf8_lossy(&output.stderr).into_owned()
        ),
        (
            Some(0),
            format!(
                "ptmx\n0\nptmx\n{}\n{}\nCapPrm:\t0000000000000000\nCapEff:\t0000000000000000\n",
                geteuid(),
                getegid()
            )
            .as_str(),
            String::new()
        )
    );
    // The build sandbox's /dev/pts is already an empty instance, so only the device tells
    // whether the command got a new one.
    assert_ne!(
        dev,
        fs::metadata("/dev/pts").unwrap().dev().to_string(),
        "/dev/pts is not a new instance"
    );
}

#[test]
fn check_refuses_one_mount_for_two_paths() {
    let ran = scratch().join("ran");
    let proc = format!("{}:/proc", numbers(Path::new("/proc")));

    assert_eq!(
        check(&[&proc, &proc], &ran),
        (
            Some(2),
            "Fatal: the jail has one mount for \"/proc\" and \"/proc\"; each must be its own \
             mount.\n"
                .into(),
            String::new()
        )
    );
    assert!(!ran.exists());
}

#[test]
fn check_refuses_a_directory_that_is_not_a_mount() {
    let dir = scratch();

    assert_check_refused(&dir, &numbers(&dir));
}

#[test]
fn check_refuses_another_inode() {
    let meta = fs::metadata("/proc").unwrap();

    assert_check_refused(
        Path::new("/proc"),
        &format!("{}:{}", meta.dev(), meta.ino() + 1),
    );
}

#[test]
fn check_refuses_a_symlink() {
    let link = scratch().join("proc");

    symlink("/proc", &link).unwrap();
    assert_check_refused(&link, &numbers(Path::new("/proc")));
}

#[test]
fn check_refuses_a_missing_path() {
    assert_check_refused(&scratch().join("missing"), &numbers(Path::new("/proc")));
}

fn check_with_binds(binds: &[&Path], target: &Path, path: &Path) -> Option<i32> {
    let binds: Vec<_> = binds.iter().map(|&bind| (bind, bind)).collect();

    check_mounts(&binds, &[(target, path)])
}

/// Checks that each path shows its file, after the binds from their sources to their targets.
fn check_mounts(binds: &[(&Path, &Path)], held: &[(&Path, &Path)]) -> Option<i32> {
    let binds: Vec<_> = binds
        .iter()
        .map(|&(source, target)| {
            [source, target].map(|path| CString::new(path.as_os_str().as_bytes()).unwrap())
        })
        .collect();
    let maps = identity_maps();
    let mut command = Command::new(CLAUDE_JAIL);

    command
        .arg("check")
        .args(
            held.iter()
                .map(|(file, path)| format!("{}:{}", numbers(file), path.display())),
        )
        .args(["--", "true"])
        .stdout(Stdio::null());
    // SAFETY: the hook runs between fork and exec and only makes syscalls on data built before
    // the fork.
    unsafe {
        command.pre_exec(move || {
            enter(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNS, &maps)?;

            for [source, target] in &binds {
                let (source, target) = (source.as_ptr(), target.as_ptr());

                if libc::mount(source, target, ptr::null(), libc::MS_BIND, ptr::null()) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }

            Ok(())
        });
    }

    command.status().unwrap().code()
}

#[test]
fn check_runs_the_command_for_a_bound_file_and_directory() {
    if no_userns_mounts() {
        return;
    }

    let base = scratch();
    let file = base.join("file");

    fs::write(&file, "").unwrap();
    assert_eq!(check_with_binds(&[&file], &file, &file), Some(0));
    assert_eq!(check_with_binds(&[&base], &base, &base), Some(0));
}

#[test]
fn check_tells_two_mounts_of_a_directory_from_one_reached_twice() {
    if no_userns_mounts() {
        return;
    }

    let base = scratch();
    let [root, git, link] = ["root", "git", "link"].map(|name| base.join(name));

    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir(&git).unwrap();
    symlink(&base, &link).unwrap();

    let through_link = link.join("root");

    assert_eq!(
        check_mounts(
            &[(&root, &root), (&root, &git)],
            &[(&root, &root), (&root, &git)]
        ),
        Some(0)
    );
    assert_eq!(
        check_mounts(&[(&root, &root)], &[(&root, &root), (&root, &through_link)]),
        Some(2)
    );
}

#[test]
fn check_accepts_the_target_of_a_symlink_in_a_mount_but_not_the_symlink() {
    if no_userns_mounts() {
        return;
    }

    let base = scratch();
    let [config, git] = ["config", "git"].map(|name| base.join(name));
    let link = config.join("git");

    fs::create_dir(&config).unwrap();
    fs::create_dir(&git).unwrap();
    symlink(&git, &link).unwrap();

    let binds = [(&*config, &*config), (&*git, &*git)];

    assert_eq!(
        check_mounts(&binds, &[(&config, &config), (&git, &git)]),
        Some(0)
    );
    assert_eq!(
        check_mounts(&binds, &[(&config, &config), (&git, &link)]),
        Some(2)
    );
}

#[test]
fn check_refuses_a_bound_file_with_a_second_link() {
    if no_userns_mounts() {
        return;
    }

    let base = scratch();
    let file = base.join("file");

    fs::write(&file, "").unwrap();
    fs::hard_link(&file, base.join("link")).unwrap();
    assert_eq!(check_with_binds(&[&file], &file, &file), Some(2));
}

#[test]
fn check_refuses_a_plain_directory_reached_through_symlinks_into_another_mount() {
    if no_userns_mounts() {
        return;
    }

    let base = scratch();
    let (outer, other) = (base.join("outer"), base.join("other"));

    fs::create_dir_all(outer.join("keep/x")).unwrap();
    fs::create_dir_all(other.join("zz")).unwrap();
    symlink(other.join("zz"), outer.join("d")).unwrap();
    symlink(outer.join("keep"), other.join("zz/e")).unwrap();

    assert_eq!(
        check_with_binds(
            &[&outer, &other],
            &outer.join("keep/x"),
            &outer.join("d/e/x")
        ),
        Some(2)
    );
}

#[test]
fn check_refuses_a_plain_directory_reached_through_a_symlink_into_a_nested_mount() {
    if no_userns_mounts() {
        return;
    }

    let base = scratch();
    let (outer, nested) = (base.join("outer"), base.join("outer/q"));

    fs::create_dir_all(nested.join("x")).unwrap();
    symlink(&nested, outer.join("d")).unwrap();

    assert_eq!(
        check_with_binds(&[&outer, &nested], &nested.join("x"), &outer.join("d/x")),
        Some(2)
    );
}

#[test]
fn check_rejects_bad_arguments() {
    let proc = format!("{}:/proc", numbers(Path::new("/proc")));

    for args in [
        vec!["check"],
        vec!["check", &proc],
        vec!["check", &proc, "--"],
        vec!["check", "1:2", "--", "true"],
        vec!["check", "x:2:/proc", "--", "true"],
        vec!["check", ":2:/proc", "--", "true"],
    ] {
        let output = Command::new(CLAUDE_JAIL).args(&args).output().unwrap();

        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "claude-jail: usage: claude-jail check DEV:INO:PATH... -- COMMAND [ARG...]\n",
            "{args:?}"
        );
    }

    if no_userns_mounts() {
        return;
    }

    let output = Command::new(CLAUDE_JAIL)
        .args(["check", &proc, "--", "/nonexistent/program"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(127));
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with("claude-jail: /nonexistent/program: "),
        "{output:?}"
    );
}
