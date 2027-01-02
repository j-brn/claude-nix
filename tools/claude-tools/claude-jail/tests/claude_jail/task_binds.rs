use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use nix::sys::stat::{Mode, SFlag, mknod};

use crate::fixture::{
    Launch, READ_ONLY_TAIL, TASK_INPUTS, checked, property, without_projects_dir,
};

#[test]
fn task_variables_without_a_role_change_nothing() {
    let mut f = Launch::new();
    let argv = |f: &Launch| {
        assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

        let argv = f.run_argv();
        let unit = property(&argv, "--unit").to_owned();

        argv.iter()
            .map(|arg| arg.replace(&unit, "UNIT"))
            .collect::<Vec<_>>()
    };
    let unset = argv(&f);

    without_projects_dir(&mut f);

    for name in TASK_INPUTS {
        let empty = matches!(
            name,
            "CLAUDE_TASK_ROLE" | "CLAUDE_TASK_PROJECTS" | "CLAUDE_BIND_RO" | "CLAUDE_BIND_RW"
        );

        f.set(name, Some(if empty { "" } else { "stale" }));
    }

    assert_eq!(argv(&f), unset);
}

#[test]
fn child_binds_the_lists_and_gets_the_task_variables() {
    let mut f = Launch::new();
    let [home, repo, task] = [&f.home, &f.repo, &f.task].map(|dir| dir.display().to_string());
    let read_only = format!("{}:{task}/t/", f.other.display());
    let writable = format!("{task}/t.out/a");
    let task_dir = format!("{task}/t");

    f.cwd = f.repo.clone();
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.set("CLAUDE_TASK_DIR", Some(&task_dir));
    f.set("CLAUDE_TASK_OUT", Some(&writable));
    f.set("CLAUDE_TASK_ADD_DIRS", Some(""));
    f.set("CLAUDE_HANDOFF_FILE", Some("handoff.md"));
    f.set("CLAUDE_BIND_RO", Some(&read_only));
    f.set("CLAUDE_BIND_RW", Some(&writable));

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();
    let unit = property(&argv, "--unit");
    let agent = format!("{}/claude-ssh/{unit}.sock", f.runtime.display());
    let set = argv.iter().position(|arg| arg == "JAIL_SET=1").unwrap();
    let ssh = argv
        .iter()
        .position(|arg| arg.starts_with("SSH_AUTH_SOCK="))
        .unwrap();

    assert_eq!(
        property(&argv, "BindPaths"),
        format!(
            "{repo} {home}/.cache/claude-jail:{home}/.cache {home}/.claude \
             {home}/.claude.json {} {home}/.local/share/extra {writable} {agent}",
            f.writable_binds(&[&f.repo])
        )
    );
    assert_eq!(
        property(&argv, "BindReadOnlyPaths"),
        format!(
            "/nix {} {} {task_dir} {} {READ_ONLY_TAIL}",
            f.read_only_binds(&[&f.repo]),
            f.other.display(),
            f.paste_dir().display()
        )
    );
    assert_eq!(
        argv[set + 1..ssh - 1],
        [
            "-E".into(),
            "CLAUDE_TASK_ROLE=child".into(),
            "-E".into(),
            format!("CLAUDE_TASK_DIR={task_dir}"),
            "-E".into(),
            format!("CLAUDE_TASK_OUT={writable}"),
            "-E".into(),
            "CLAUDE_HANDOFF_FILE=handoff.md".into(),
        ]
    );
    assert!(
        !argv.iter().any(|arg| arg.starts_with("CLAUDE_BIND_")),
        "{argv:?}"
    );
    assert_eq!(
        checked(&argv),
        f.checks(
            &f.repo,
            &[&f.repo],
            &[
                &f.home.join(".local/share/extra"),
                &f.other,
                &f.task.join("t"),
                &f.task.join("t.out/a"),
            ]
        )
    );
}

#[test]
fn child_guards_a_repository_it_binds_writable() {
    let mut f = Launch::new();
    let out = f.task.join("t.out/a");
    let [home, repo] = [&f.home, &f.repo].map(|dir| dir.display().to_string());

    fs::create_dir(out.join(".git")).unwrap();
    fs::write(out.join(".git/HEAD"), "").unwrap();
    f.cwd = f.repo.clone();
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.set("CLAUDE_BIND_RO", f.task.join("t").to_str());
    f.set("CLAUDE_BIND_RW", out.to_str());

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();
    let agent = format!(
        "{}/claude-ssh/{}.sock",
        f.runtime.display(),
        property(&argv, "--unit")
    );
    let repos = [f.repo.as_path(), out.as_path()];

    assert_eq!(
        property(&argv, "BindPaths"),
        format!(
            "{repo} {home}/.cache/claude-jail:{home}/.cache {home}/.claude \
             {home}/.claude.json {} {home}/.local/share/extra {} {agent}",
            f.writable_binds(&repos),
            out.display()
        )
    );
    assert_eq!(
        property(&argv, "BindReadOnlyPaths"),
        format!(
            "/nix {} {} {} {READ_ONLY_TAIL}",
            f.read_only_binds(&repos),
            f.task.join("t").display(),
            f.paste_dir().display()
        )
    );
    assert_eq!(
        fs::read_to_string(out.join(".git/commondir")).unwrap(),
        "./\n"
    );
    assert_eq!(
        checked(&argv),
        f.checks(
            &f.repo,
            &repos,
            &[&f.home.join(".local/share/extra"), &f.task.join("t"), &out]
        )
    );
}

#[test]
fn meta_binds_the_task_directory_without_a_search() {
    let mut f = Launch::new();
    let sock = f.task.join("t.sock");

    mknod(&sock, SFlag::S_IFSOCK, Mode::S_IRUSR | Mode::S_IWUSR, 0).unwrap();
    f.cwd = f.task.join("t");
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));
    f.set("CLAUDE_BIND_RO", f.task.join("t.out").to_str());
    f.set("CLAUDE_BIND_RW", sock.to_str());
    f.assert_root(&f.task.join("t"), "");

    let argv = f.run_argv();

    assert!(
        property(&argv, "BindPaths").contains(&format!(" {} ", sock.display())),
        "{argv:?}"
    );
    assert!(
        property(&argv, "BindReadOnlyPaths")
            .contains(&format!(" {} ", f.task.join("t.out").display())),
        "{argv:?}"
    );
    assert_eq!(
        checked(&argv),
        f.checks(
            &f.task.join("t"),
            &[],
            &[
                &f.home.join(".local/share/extra"),
                &f.task.join("t.out"),
                &sock,
            ]
        )
    );
}

#[test]
fn meta_binds_the_projects_directory_read_only_when_asked() {
    let mut f = Launch::new();
    let code = f.home.join("Code");

    f.cwd = f.task.join("t");
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));
    f.set("CLAUDE_TASK_PROJECTS", code.to_str());
    f.assert_root(&f.task.join("t"), "");

    let argv = f.run_argv();

    assert!(
        property(&argv, "BindReadOnlyPaths").contains(&format!(" {} ", code.display())),
        "{argv:?}"
    );
    assert!(
        !property(&argv, "BindPaths").contains(&code.display().to_string()),
        "{argv:?}"
    );
    assert!(
        argv.contains(&format!("CLAUDE_TASK_PROJECTS={}", code.display())),
        "{argv:?}"
    );
    assert_eq!(
        checked(&argv),
        f.checks(
            &f.task.join("t"),
            &[],
            &[&f.home.join(".local/share/extra"), &code,]
        )
    );
}

#[test]
fn meta_binds_a_repository_inside_the_projects_directory_as_well() {
    let mut f = Launch::new();
    let code = f.home.join("Code");

    f.cwd = f.task.join("t");
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));
    f.set("CLAUDE_TASK_PROJECTS", code.to_str());
    f.set("CLAUDE_BIND_RO", f.other.clone().to_str());
    f.assert_root(&f.task.join("t"), "");

    let argv = f.run_argv();

    assert!(
        property(&argv, "BindReadOnlyPaths").contains(&format!(
            " {} {} ",
            f.other.display(),
            code.display()
        )),
        "{argv:?}"
    );
    assert_eq!(
        checked(&argv),
        f.checks(
            &f.task.join("t"),
            &[],
            &[&f.home.join(".local/share/extra"), &f.other, &code,]
        )
    );
}

#[test]
fn refuses_the_projects_directory_outside_a_meta_session() {
    for role in ["child", ""] {
        let mut f = Launch::new();

        f.cwd = f.repo.clone();
        f.set("CLAUDE_HOST_EXEC", Some("off"));
        f.set("CLAUDE_TASK_ROLE", Some(role));
        f.set("CLAUDE_TASK_PROJECTS", f.home.join("Code").to_str());
        f.assert_refused("Fatal: CLAUDE_TASK_PROJECTS needs CLAUDE_TASK_ROLE=meta.\n");
    }
}

#[test]
fn refuses_a_value_other_than_the_projects_directory() {
    let mut f = Launch::new();
    let home = f.home.display().to_string();

    f.cwd = f.task.join("t");
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));

    for value in ["~/Code/other", "~/Code/", "~/Code/other/..", "Code"] {
        let value = value.replace('~', &home);

        f.set("CLAUDE_TASK_PROJECTS", Some(&value));
        f.assert_refused(&format!(
            "Fatal: CLAUDE_TASK_PROJECTS must be the canonical projects directory, and {value:?} \
             is not.\n"
        ));
    }
}

#[test]
fn refuses_a_projects_directory_that_is_a_file() {
    let mut f = Launch::new();
    let file = f.home.join("Code/file");

    fs::write(&file, "").unwrap();
    f.config["projectsDir"] = file.to_str().unwrap().into();
    f.cwd = f.task.join("t");
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));
    f.set("CLAUDE_TASK_PROJECTS", file.to_str());
    f.assert_refused(&format!(
        "Fatal: CLAUDE_TASK_PROJECTS {file:?} is not a directory.\n"
    ));
}

#[test]
fn refuses_a_projects_directory_that_holds_home_or_meets_the_task_root() {
    let mut f = Launch::new();
    let home = format!("is or contains HOME {:?}", f.home);
    let task_root = format!("is, contains or lies below the task root {:?}", f.task);
    let cases = [
        (f.home.clone(), &home),
        (f.base.clone(), &home),
        (f.home.join(".local"), &task_root),
        (f.task.clone(), &task_root),
        (f.task.join("t.out"), &task_root),
    ];

    f.cwd = f.task.join("t");
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));

    for (dir, reason) in cases {
        f.config["projectsDir"] = dir.to_str().unwrap().into();
        f.set("CLAUDE_TASK_PROJECTS", dir.to_str());
        f.assert_refused(&format!(
            "Fatal: refusing to bind the projects directory {dir:?}, since it {reason}.\n"
        ));
    }
}

#[test]
fn refuses_an_entry_bound_twice() {
    let mut f = Launch::new();
    let other = f.other.display().to_string();
    let task = f.task.join("t").display().to_string();

    f.cwd = f.repo.clone();
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.set("CLAUDE_BIND_RO", Some(&format!("{other}:{other}:{task}")));
    f.assert_refused(&format!(
        "Fatal: {0:?} and {0:?} are the same file; each path may be bound only once.\n",
        f.other
    ));
}

#[test]
fn refuses_the_root_bound_again_as_an_entry() {
    let mut f = Launch::new();
    let root = f.task.join("t");

    f.cwd = root.clone();
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("meta"));
    f.set("CLAUDE_BIND_RO", root.to_str());
    f.assert_refused(&format!(
        "Fatal: {root:?} and {root:?} are the same file; each path may be bound only once.\n"
    ));
}

/// Variable, value, refused entry and reason. `~` is the home and `@` the task root.
fn refused_bind_entries() -> [(&'static str, &'static str, &'static str, &'static str); 24] {
    let canonical = "is not a canonical path: it is relative, missing, or reached through a \
                     symlink or \"..\"";
    let neither = "is neither a repository below the projects directory nor a task or out \
                   directory directly below the task root";
    let shape = "is not a task socket or a child's out directory";

    [
        ("CLAUDE_BIND_RO", "~/.ssh", "~/.ssh", neither),
        (
            "CLAUDE_BIND_RO",
            "~/Code/other/../other",
            "~/Code/other/../other",
            canonical,
        ),
        ("CLAUDE_BIND_RO", ".", ".", canonical),
        ("CLAUDE_BIND_RO", "~/Code/other:", "", canonical),
        ("CLAUDE_BIND_RO", "~/Code/link", "~/Code/link", canonical),
        ("CLAUDE_BIND_RO", "~/Code/plain", "~/Code/plain", neither),
        ("CLAUDE_BIND_RO", "~/Code", "~/Code", neither),
        ("CLAUDE_BIND_RO", "~/Code/bare", "~/Code/bare", neither),
        ("CLAUDE_BIND_RO", "@", "@", neither),
        (
            "CLAUDE_BIND_RO",
            "@/t/file",
            "@/t/file",
            "is not a directory",
        ),
        ("CLAUDE_BIND_RO", "@/t/sub", "@/t/sub", neither),
        (
            "CLAUDE_BIND_RO",
            "@/t.out/a/deep",
            "@/t.out/a/deep",
            neither,
        ),
        ("CLAUDE_BIND_RO", "@/Bad", "@/Bad", neither),
        ("CLAUDE_BIND_RO", "@/.out", "@/.out", neither),
        ("CLAUDE_BIND_RW", "~/Code/other", "~/Code/other", shape),
        ("CLAUDE_BIND_RW", "@", "@", shape),
        ("CLAUDE_BIND_RW", "@/t/deep", "@/t/deep", shape),
        ("CLAUDE_BIND_RW", "@/t.out", "@/t.out", shape),
        ("CLAUDE_BIND_RW", "@/t", "@/t", shape),
        ("CLAUDE_BIND_RW", "@/u.sock", "@/u.sock", shape),
        ("CLAUDE_BIND_RW", "@/Bad.sock", "@/Bad.sock", shape),
        ("CLAUDE_BIND_RW", "@/t.out/s", "@/t.out/s", shape),
        ("CLAUDE_BIND_RW", "@/t.out/a/deep", "@/t.out/a/deep", shape),
        (
            "CLAUDE_BIND_RW",
            "@/t/file",
            "@/t/file",
            "is not a directory or a socket",
        ),
    ]
}

#[test]
fn refuses_invalid_bind_entries() {
    let task = "~/.local/state/claude-task";

    for (name, list, entry, reason) in refused_bind_entries() {
        let mut f = Launch::new();
        let code = f.home.join("Code");
        let home = f.home.display().to_string();
        let expand = |path: &str| path.replace('@', task).replace('~', &home);
        let entry = PathBuf::from(expand(entry));

        symlink(&f.other, code.join("link")).unwrap();
        fs::create_dir(code.join("plain")).unwrap();
        fs::create_dir_all(code.join("bare/.git")).unwrap();
        fs::create_dir(code.join(".git")).unwrap();
        fs::write(code.join(".git/HEAD"), "").unwrap();
        fs::write(f.task.join("t/file"), "").unwrap();
        fs::create_dir_all(f.task.join("t/deep")).unwrap();
        fs::create_dir(f.task.join("t/sub")).unwrap();
        fs::create_dir(f.task.join("t.out/a/deep")).unwrap();
        fs::create_dir(f.task.join("Bad")).unwrap();
        fs::create_dir(f.task.join(".out")).unwrap();
        fs::create_dir(f.task.join("u.sock")).unwrap();

        for sock in ["Bad.sock", "t.out/s"] {
            mknod(
                &f.task.join(sock),
                SFlag::S_IFSOCK,
                Mode::S_IRUSR | Mode::S_IWUSR,
                0,
            )
            .unwrap();
        }

        f.cwd = f.repo.clone();
        f.set("CLAUDE_HOST_EXEC", Some("off"));
        f.set("CLAUDE_TASK_ROLE", Some("child"));
        f.set(name, Some(&expand(list)));
        f.assert_refused(&format!("Fatal: {name} entry {entry:?} {reason}.\n"));
    }
}
