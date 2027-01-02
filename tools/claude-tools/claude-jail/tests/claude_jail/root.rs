use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::fixture::{Launch, NOT_A_REPOSITORY, Target, checked, property, without_projects_dir};

const HOME_FATAL: &str =
    "Fatal: refusing to launch from HOME, since this would expose everything.\n";

#[test]
fn ignores_the_worktree_in_the_git_config() {
    let worktrees: [fn(&Launch) -> PathBuf; 3] = [
        |_| "..".into(),
        |f| f.home.clone(),
        |f| f.base.join("elsewhere"),
    ];

    for worktree in worktrees {
        let f = Launch::new();

        fs::create_dir(f.base.join("elsewhere")).unwrap();
        fs::write(
            f.repo.join(".git/config"),
            format!("[core]\n\tworktree = {}\n", worktree(&f).display()),
        )
        .unwrap();
        f.assert_root(&f.repo, "");
    }
}

#[test]
fn ignores_the_git_environment() {
    let mut f = Launch::new();
    let other = f.base.join("other");
    let repo = f.repo.clone();

    fs::create_dir_all(other.join(".git")).unwrap();
    fs::write(other.join(".git/HEAD"), "").unwrap();
    f.set("GIT_DIR", Some(other.join(".git").to_str().unwrap()));
    f.set("GIT_WORK_TREE", Some(other.to_str().unwrap()));
    f.set("GIT_CEILING_DIRECTORIES", Some(repo.to_str().unwrap()));
    f.assert_root(&f.repo, "");
}

#[test]
fn accepts_a_gitdir_file_and_binds_it_read_only() {
    let f = Launch::new();
    let git = f.repo.join(".git");

    fs::remove_dir_all(&git).unwrap();
    fs::write(&git, "gitdir: /nonexistent\n").unwrap();
    f.assert_root(&f.repo, "");

    let argv = f.run_argv();

    assert!(
        property(&argv, "BindReadOnlyPaths").starts_with(&format!(
            "/nix {} {} ",
            git.display(),
            f.read_only_binds(&[])
        )),
        "{argv:?}"
    );
    assert!(property(&argv, "BindPaths").contains(&format!(
        "{} {}/.local/share/extra",
        f.writable_binds(&[]),
        f.home.display()
    )));
    assert_eq!(checked(&argv)[..3], f.checks_of(&[&f.repo, &git]));
}

#[test]
fn stops_at_an_invalid_git_entry_and_refuses_it_in_the_root() {
    for entry in ["empty", "file", "symlink"] {
        let mut f = Launch::new();
        let sub = f.repo.join("sub");
        let git = sub.join(".git");
        let target = f.base.join("target");

        fs::create_dir(sub.join("deep")).unwrap();

        match entry {
            "empty" => fs::create_dir(&git).unwrap(),
            "file" => fs::write(&git, "not a gitdir\n").unwrap(),
            _ => {
                fs::create_dir(&target).unwrap();
                fs::write(target.join("HEAD"), "").unwrap();
                symlink(&target, &git).unwrap();
            }
        }

        f.cwd = sub.join("deep");
        f.assert_root(&f.cwd, NOT_A_REPOSITORY);
        fs::remove_file(f.base.join("run.argv")).unwrap();
        f.cwd = sub;
        f.assert_refused(&format!(
            "{NOT_A_REPOSITORY}Fatal: {git:?} is not a repository: it needs a HEAD and your \
             ownership, or must be a gitdir file; repair or remove it.\n"
        ));
    }
}

#[test]
fn stops_at_the_nearest_git_entry() {
    let f = Launch::new();
    let sub = f.repo.join("sub");

    fs::create_dir(sub.join(".git")).unwrap();
    fs::write(sub.join(".git/HEAD"), "").unwrap();
    f.assert_root(&sub, "");
}

#[test]
fn refuses_to_launch_from_home() {
    let f = Launch::new();

    fs::remove_dir_all(f.repo.join(".git")).unwrap();
    fs::create_dir(f.home.join(".git")).unwrap();
    fs::write(f.home.join(".git/HEAD"), "").unwrap();
    f.assert_refused(HOME_FATAL);
}

#[test]
fn refuses_to_launch_from_a_directory_that_contains_home() {
    let mut f = Launch::new();

    fs::write(f.base.join(".git/HEAD"), "").unwrap();
    fs::create_dir(f.base.join("other")).unwrap();
    f.cwd = f.base.join("other");
    f.assert_refused(HOME_FATAL);
}

#[test]
fn refuses_to_launch_from_home_reached_through_a_symlink() {
    let mut f = Launch::new();
    let link = f.base.join("home-link");

    symlink(&f.home, &link).unwrap();
    f.cwd = link.clone();
    f.set("HOME", Some(link.to_str().unwrap()));
    f.assert_refused(&format!(
        "Warning: Not in a git repository; assuming current directory\n{HOME_FATAL}"
    ));
}

#[test]
fn refuses_a_current_directory_reached_through_a_symlink() {
    for in_repo in [false, true] {
        let mut f = Launch::new();
        let link = f.base.join("link");
        let (target, cwd, real) = if in_repo {
            (f.repo.clone(), link.join("sub"), f.repo.join("sub"))
        } else {
            (f.base.join("other"), link.clone(), f.base.join("other"))
        };

        fs::create_dir_all(&target).unwrap();
        symlink(&target, &link).unwrap();
        f.set("PWD", Some(cwd.to_str().unwrap()));
        f.cwd = cwd;
        f.assert_refused(&format!(
            "Fatal: the current directory is {real:?}, reached through a symlink as {:?}; \
             launch from the real path if that is the directory you mean.\n",
            f.cwd
        ));
    }
}

#[test]
fn launches_when_pwd_names_no_other_path() {
    for pwd in ["cwd", "cwd/", "base", "/nonexistent", ".", "", "unset"] {
        let mut f = Launch::new();
        let cwd = f.cwd.display().to_string();
        let pwd = match pwd {
            "cwd" => Some(cwd),
            "cwd/" => Some(format!("{cwd}/")),
            "base" => Some(f.base.display().to_string()),
            "unset" => None,
            other => Some(other.to_owned()),
        };

        f.set("PWD", pwd.as_deref());
        f.assert_root(&f.repo, "");
    }
}

#[test]
fn refuses_a_root_that_overlaps_the_job_root() {
    for exists in [false, true] {
        for below in ["", "claude-job", "claude-job/1-2"] {
            let mut f = Launch::new();
            let state = f.home.join(".local/state");
            let jobs = state.join("claude-job");

            fs::remove_dir_all(&f.task).unwrap();

            if exists || !below.is_empty() {
                fs::create_dir_all(jobs.join("1-2")).unwrap();
            }

            f.cwd = fs::canonicalize(state.join(below)).unwrap();
            f.assert_refused(&format!(
                "{NOT_A_REPOSITORY}Fatal: refusing to launch from {:?}, since it is, contains or \
                 lies below the job root {jobs:?}.\n",
                f.cwd
            ));
        }
    }
}

#[test]
fn refuses_a_root_in_a_state_directory_of_a_host_service() {
    for link in [None, Some(".local/state"), Some(".local/state/claude-gh")] {
        for below in ["", "deep"] {
            let mut f = Launch::new();
            let gh = f.home.join(".local/state/claude-gh");

            fs::create_dir_all(gh.join("deep")).unwrap();

            if let Some(link) = link {
                move_behind_a_link(&f.home.join(link), &f.base.join("disk"));
            }

            f.cwd = fs::canonicalize(gh.join(below)).unwrap();
            f.assert_refused(&state_refusal(&f.cwd, &gh));
        }
    }
}

#[test]
fn refuses_a_root_that_holds_a_part_of_the_way_to_a_state_directory() {
    let mut f = Launch::new();
    let local = f.home.join(".local");

    move_behind_a_link(&local.join("state"), &f.base.join("disk"));
    f.cwd.clone_from(&local);
    f.assert_refused(&state_refusal(&local, &local.join("state/claude-task")));

    let mut f = Launch::new();
    let gh = f.home.join(".local/state/claude-gh");
    let disk = f.base.join("disk");

    fs::create_dir(&gh).unwrap();
    fs::create_dir(&disk).unwrap();
    move_behind_a_link(&gh, &disk.join("gh"));
    f.cwd.clone_from(&disk);
    f.assert_refused(&state_refusal(&disk, &gh));
}

#[test]
fn a_state_link_that_does_not_resolve_refuses_only_a_root_that_holds_its_target() {
    for (link, state) in [
        (".local/state", ".local/state/claude-task"),
        (".local/state/claude-gh", ".local/state/claude-gh"),
    ] {
        let mut f = Launch::new();
        let (link, disk) = (f.home.join(link), f.base.join("disk"));

        // The fixture creates only the first of the two.
        let _ = fs::remove_dir_all(&link);
        fs::create_dir(&disk).unwrap();
        symlink(disk.join("missing"), &link).unwrap();
        f.cwd.clone_from(&disk);
        f.assert_refused(&state_refusal(&disk, &f.home.join(state)));

        f.cwd.clone_from(&f.repo);
        f.assert_root(&f.repo, "");
    }
}

#[test]
fn refuses_a_meta_root_that_holds_another_state_directory() {
    let mut f = Launch::new();
    let gh = f.home.join(".local/state/claude-gh");
    let task = f.task.join("t");

    fs::create_dir(task.join("gh")).unwrap();
    symlink(task.join("gh"), &gh).unwrap();
    f.cwd.clone_from(&task);
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));
    f.assert_refused(
        state_refusal(&task, &gh)
            .strip_prefix(NOT_A_REPOSITORY)
            .unwrap(),
    );
}

#[test]
fn launches_from_another_state_directory() {
    for dir in [
        ".local/state/claude-gh-notes",
        ".local/state/other",
        ".config/git",
    ] {
        let mut f = Launch::new();

        f.cwd = f.home.join(dir);
        fs::create_dir_all(&f.cwd).unwrap();
        f.assert_root(&f.cwd, NOT_A_REPOSITORY);
    }
}

#[test]
fn refuses_a_root_that_overlaps_a_reserved_path_except_around_the_git_configuration() {
    let git = Some((".config/git", Target::Dir("dots/git")));

    for (link, root, reserved) in [
        (None, ".claude", Some(".claude")),
        (None, ".claude/skills", Some(".claude")),
        (
            Some((".claude", Target::Dir("dots/claude"))),
            "dots",
            Some(".claude"),
        ),
        (None, ".cache/x", Some(".cache")),
        (None, ".local/state/nix", Some(".local/state/nix")),
        (
            None,
            ".local/state/claude-github",
            Some(".local/state/claude-github"),
        ),
        (
            Some((".nix-profile", Target::Dir("profile"))),
            "profile",
            Some(".nix-profile"),
        ),
        (None, ".config/git/hooks", Some(".config/git")),
        (git, "dots/git/hooks", Some(".config/git")),
        (git, "dots/git", None),
        (git, "dots", None),
        (
            Some((".config/git/config", Target::File("dots/gitconfig"))),
            "dots",
            None,
        ),
        (
            Some((".gitconfig", Target::File("dots/gitconfig"))),
            "dots",
            None,
        ),
        (None, ".config/git", None),
        (None, ".config", None),
        (None, ".config/other", None),
        (None, ".claude-mem", None),
    ] {
        let mut f = Launch::new();

        f.cwd = f.home.join(root);
        fs::create_dir_all(&f.cwd).unwrap();

        if let Some((link, target)) = link {
            f.link(link, target);
        }

        match reserved {
            Some(reserved) => f.assert_refused(&state_refusal(&f.cwd, &f.home.join(reserved))),
            None => f.assert_root(&f.cwd, NOT_A_REPOSITORY),
        }
    }
}

fn move_behind_a_link(dir: &Path, to: &Path) {
    fs::rename(dir, to).unwrap();
    symlink(to, dir).unwrap();
}

fn state_refusal(root: &Path, dir: &Path) -> String {
    format!(
        "{NOT_A_REPOSITORY}Fatal: refusing to launch from {root:?}, since it is, contains or lies \
         below {dir:?}.\n"
    )
}

#[test]
fn refuses_a_root_that_holds_the_projects_dir() {
    let fatal = |root: &Path, projects_dir: &Path| {
        format!(
            "Fatal: refusing to launch from {root:?}, since it is or contains the projects \
             directory {projects_dir:?}.\n"
        )
    };
    let mut f = Launch::new();
    let code = f.home.join("Code");

    f.cwd = code.clone();
    f.assert_refused(&format!("{NOT_A_REPOSITORY}{}", fatal(&code, &code)));

    f.config["projectsDir"] = serde_json::json!(f.other);
    f.assert_refused(&format!("{NOT_A_REPOSITORY}{}", fatal(&code, &f.other)));

    without_projects_dir(&mut f);
    f.assert_root(&code, NOT_A_REPOSITORY);

    let mut f = Launch::new();
    let code = f.home.join("Code");

    fs::create_dir(code.join(".git")).unwrap();
    fs::write(code.join(".git/HEAD"), "").unwrap();
    fs::create_dir(code.join("plain")).unwrap();
    f.cwd = code.join("plain");
    f.assert_refused(&fatal(&code, &code));
}
