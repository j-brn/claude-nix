use std::env;
use std::fs::{self, DirBuilder};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use crate::fixture::{Launch, checked, joined_binds, property};

fn guarded_file(path: &Path) -> bool {
    path.extension().is_some() || path.ends_with("config") || path.ends_with("commondir")
}

#[test]
fn refuses_a_symlinked_or_mistyped_guarded_entry() {
    for entry in [
        ".cache/claude-jail",
        ".claude/agents",
        ".claude/settings.json",
        "repo/.git/config.worktree",
        "repo/.git/commondir",
        "repo/.git/hooks",
        "repo/.git/worktrees/wt/commondir",
        "repo/.git/worktrees/wt/config.worktree",
    ] {
        for case in ["symlink", "dangling symlink", "other type", "second link"] {
            let f = Launch::new();
            let elsewhere = f.base.join("elsewhere");
            let path = f.home.join(entry);
            let is_file = guarded_file(&path);

            if case == "second link" && !is_file {
                continue;
            }

            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::create_dir(&elsewhere).unwrap();

            match case {
                "symlink" => symlink(&elsewhere, &path),
                "dangling symlink" => symlink(elsewhere.join("missing"), &path),
                "other type" if is_file => fs::create_dir(&path),
                "other type" => fs::write(&path, ""),
                _ => fs::write(&path, "").and_then(|()| fs::hard_link(&path, elsewhere.join("a"))),
            }
            .unwrap();
            f.assert_refused(&guard_refusal(&path, is_file));
            assert_eq!(
                fs::read_dir(&elsewhere).unwrap().count(),
                usize::from(case == "second link"),
                "{entry} {case}"
            );
        }
    }
}

#[test]
fn refuses_a_symlinked_cache_without_creating_through_it() {
    let f = Launch::new();
    let elsewhere = f.base.join("elsewhere");

    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, f.home.join(".cache")).unwrap();
    f.assert_refused(&guard_refusal(&f.home.join(".cache/claude-jail"), false));
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
}

fn guard_refusal(path: &Path, is_file: bool) -> String {
    format!(
        "Fatal: {path:?} is a symlink, was replaced while it was checked, or is not a {} owned by \
         you.\n",
        if is_file {
            "file with a single link"
        } else {
            "directory"
        }
    )
}

#[test]
fn creates_missing_guarded_entries() {
    let f = Launch::new();

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    for (path, _) in f.guarded(&[&f.repo]) {
        let meta = fs::symlink_metadata(&path).unwrap();

        assert!(
            if guarded_file(&path) {
                meta.is_file()
            } else {
                meta.is_dir()
            },
            "{path:?}"
        );

        if guarded_file(&path) {
            let content = if path.ends_with("commondir") {
                "./\n"
            } else {
                ""
            };

            assert_eq!(fs::read_to_string(&path).unwrap(), content, "{path:?}");
        }
    }

    assert!(!f.repo.join(".git/worktrees").exists());
    assert!(
        fs::symlink_metadata(f.home.join(".cache/claude-jail"))
            .unwrap()
            .is_dir()
    );
}

#[test]
fn guards_the_worktrees_of_the_repository() {
    let f = Launch::new();
    let worktrees = f.repo.join(".git/worktrees");
    let (a, b) = (worktrees.join("a"), worktrees.join("b"));

    fs::create_dir_all(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("commondir"), "../..").unwrap();

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let mut expected = f.guarded(&[&f.repo]);

    expected.splice(
        5..5,
        [
            (worktrees.clone(), true),
            (a.clone(), true),
            (a.join("commondir"), false),
            (a.join("config.worktree"), false),
            (b.clone(), true),
            (b.join("commondir"), false),
            (b.join("config.worktree"), false),
        ],
    );

    let argv = f.run_argv();
    let extra = f.home.join(".local/share/extra");
    let paste = f.paste_dir();
    let paths: Vec<&Path> = [f.repo.as_path()]
        .into_iter()
        .chain(expected.iter().map(|(path, _)| path.as_path()))
        .chain([extra.as_path(), paste.as_path()])
        .collect();

    assert_eq!(fs::read_to_string(a.join("commondir")).unwrap(), "../..");
    assert_eq!(fs::read_to_string(b.join("commondir")).unwrap(), "../..\n");
    assert!(
        property(&argv, "BindPaths").starts_with(&format!(
            "{} {home}/.cache/claude-jail:{home}/.cache {home}/.claude {home}/.claude.json {} \
             {home}/.local/share/extra ",
            f.repo.display(),
            joined_binds(&expected, true),
            home = f.home.display(),
        )),
        "{argv:?}"
    );
    assert!(
        property(&argv, "BindReadOnlyPaths")
            .starts_with(&format!("/nix {} ", joined_binds(&expected, false))),
        "{argv:?}"
    );
    assert_eq!(checked(&argv), f.checks_of(&paths));
}

#[test]
fn refuses_a_commondir_that_names_another_directory() {
    for (entry, content, common) in [
        (".git/commondir", "../..\n", "./"),
        (".git/commondir", "", "./"),
        (".git/commondir", "./.\n", "./"),
        (".git/commondir", ".\n\n", "./"),
        (".git/worktrees/wt/commondir", "/elsewhere\n", "../.."),
    ] {
        let f = Launch::new();
        let path = f.repo.join(entry);

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        f.assert_refused(&format!(
            "Fatal: {path:?} must contain {common:?}, as git writes it, and does not; check which \
             directory it names and restore it.\n"
        ));
    }
}

#[test]
fn rewrites_an_old_commondir_in_place() {
    for content in [".", ".\n"] {
        let f = Launch::new();
        let path = f.repo.join(".git/commondir");

        fs::write(&path, content).unwrap();

        let ino = fs::metadata(&path).unwrap().ino();

        assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "./\n", "{content:?}");
        assert_eq!(fs::metadata(&path).unwrap().ino(), ino);
    }
}

#[test]
fn refuses_an_old_commondir_with_a_second_link() {
    let f = Launch::new();
    let path = f.repo.join(".git/commondir");
    let link = f.base.join("link");

    fs::write(&path, ".\n").unwrap();
    fs::hard_link(&path, &link).unwrap();
    f.assert_refused(&guard_refusal(&path, true));
    assert_eq!(fs::read_to_string(&path).unwrap(), ".\n");
    assert_eq!(fs::read_to_string(&link).unwrap(), ".\n");
}

#[test]
fn keeps_an_old_commondir_it_cannot_rewrite() {
    let f = Launch::new();
    let path = f.repo.join(".git/commondir");

    fs::write(&path, ".\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    assert_eq!(
        f.run(),
        (
            Some(7),
            format!(
                "Warning: cannot rewrite {path:?} to \"./\": Permission denied (os error 13); \
                 write it there by hand.\n"
            )
        ),
        "{}",
        f.read("stderr")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), ".\n");
}

#[test]
fn refuses_worktrees_it_cannot_guard() {
    for case in ["symlinked dir", "symlinked entry", "unreadable", "too many"] {
        let f = Launch::new();
        let worktrees = f.repo.join(".git/worktrees");
        let elsewhere = f.base.join("elsewhere");

        fs::create_dir(&elsewhere).unwrap();

        let refusal = match case {
            "symlinked dir" => {
                symlink(&elsewhere, &worktrees).unwrap();
                guard_refusal(&worktrees, false)
            }
            "symlinked entry" => {
                fs::create_dir(&worktrees).unwrap();
                symlink(&elsewhere, worktrees.join("x")).unwrap();
                guard_refusal(&worktrees.join("x"), false)
            }
            "unreadable" => {
                DirBuilder::new().mode(0o311).create(&worktrees).unwrap();
                format!("Fatal: cannot list {worktrees:?}: Permission denied (os error 13).\n")
            }
            _ => {
                for n in 0..=256 {
                    fs::create_dir_all(worktrees.join(n.to_string())).unwrap();
                }

                format!(
                    "Fatal: {worktrees:?} holds more than 256 worktrees; prune stale ones outside \
                     the jail.\n"
                )
            }
        };
        let outcome = f.run();

        if case == "unreadable" {
            fs::set_permissions(&worktrees, fs::Permissions::from_mode(0o755)).unwrap();
        }

        assert_eq!(outcome, (Some(2), refusal), "{}", f.read("stderr"));
        assert!(f.run_argv().is_empty());
    }
}

#[test]
fn accepts_as_many_worktrees_as_the_cap() {
    let f = Launch::new();

    for n in 0..256 {
        fs::create_dir_all(f.repo.join(format!(".git/worktrees/{n}"))).unwrap();
    }

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
}

// The launcher pins the common dir with "./" because git fails on an empty commondir and libgit2
// calls a path relative only when it starts with "./" or "../", so it reads "." as its cwd.
#[test]
fn git_works_with_a_commondir_naming_the_git_dir_itself() {
    let f = Launch::new();
    let (base, repo) = (&f.base, &f.repo);
    let command = |program: &str, dir: &Path| {
        let mut command = Command::new(program);

        for (name, _) in env::vars_os() {
            if name.as_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }

        command
            .current_dir(dir)
            .env("HOME", base)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");

        command
    };
    let git = |dir: &Path, args: &[&str]| {
        command("git", dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap()
    };
    let succeeds = |dir: &Path, args: &[&str]| {
        let output = git(dir, args);

        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        String::from_utf8(output.stdout).unwrap()
    };
    let remote = base.join("remote.git");

    fs::remove_dir_all(repo.join(".git")).unwrap();
    succeeds(base, &["init", "-q", "--bare", "remote.git"]);
    succeeds(repo, &["init", "-q"]);
    fs::write(repo.join(".git/commondir"), "").unwrap();
    assert!(!git(repo, &["status"]).status.success());
    fs::write(repo.join(".git/commondir"), ".\n").unwrap();
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert_eq!(
        fs::read_to_string(repo.join(".git/commondir")).unwrap(),
        "./\n"
    );
    fs::write(repo.join("a"), "a").unwrap();

    let common = succeeds(repo, &["rev-parse", "--git-common-dir"]);

    assert_eq!(
        fs::canonicalize(repo.join(common.trim_end())).unwrap(),
        fs::canonicalize(repo.join(".git")).unwrap()
    );

    for args in [
        &["add", "a"][..],
        &["commit", "-q", "-m", "a"],
        &["status", "--short"],
        &["remote", "add", "origin", remote.to_str().unwrap()],
        &["push", "-q", "origin", "HEAD:main"],
        &["fetch", "-q", "origin"],
        &["worktree", "add", "-q", "../wt"],
        &["worktree", "list"],
    ] {
        succeeds(repo, args);
    }

    succeeds(&f.home.join("wt"), &["status", "--short"]);

    for args in [&["worktree", "remove", "../wt"][..], &["gc", "-q"]] {
        succeeds(repo, args);
    }

    let output = command("git2", repo)
        .args(["cat-file", "-t", "HEAD"])
        .output()
        .unwrap();

    assert_eq!(
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout)
        ),
        (Some(0), "commit\n".into()),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
