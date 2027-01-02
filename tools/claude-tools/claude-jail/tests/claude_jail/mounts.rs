use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use crate::fixture::{Launch, NOT_A_REPOSITORY, Target, checked, numbers, property};
use crate::job;

#[test]
fn refuses_an_extra_path_through_a_symlink() {
    let entry = ".local/share/extra";

    for link in [".local/share/extra", ".local/share"] {
        let mut f = Launch::new();
        let target = f.home.join(".ssh");

        fs::create_dir_all(f.home.join(link).parent().unwrap()).unwrap();
        symlink(&target, f.home.join(link)).unwrap();
        f.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_refused(&format!(
            "Fatal: extraBindPaths entry {:?} is or passes through a symlink, is not a directory \
             or cannot be created.\n",
            f.home.join(entry)
        ));
        assert!(!target.join("extra").exists());
    }
}

fn bind_refusal(path: &Path, other: &Path) -> String {
    format!("Fatal: refusing to bind {path:?}, since it is, contains or lies below {other:?}.\n")
}

#[test]
fn refuses_an_extra_path_at_the_task_root() {
    for entry in [
        ".local/state/claude-task",
        ".local/state",
        ".local",
        ".local/state/claude-task/t",
    ] {
        let mut f = Launch::new();

        f.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_refused(&bind_refusal(&f.home.join(entry), &f.task));
    }

    for entry in [".local/state", ".local/state/claude-task/x"] {
        let mut f = Launch::new();

        fs::remove_dir_all(&f.task).unwrap();
        f.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_refused(&bind_refusal(
            &f.home.join(entry),
            &f.home.join(".local/state/claude-task"),
        ));
        assert!(!f.task.exists());
    }

    let mut f = Launch::new();

    f.config["extraBindPaths"] = serde_json::json!([".local/state/claude-task/x"]);
    f.assert_refused(&bind_refusal(
        &f.home.join(".local/state/claude-task/x"),
        &f.task,
    ));
    assert!(!f.task.join("x").exists());

    for entry in ["tasks", "tasks/x"] {
        let mut f = Launch::new();

        fs::remove_dir_all(&f.task).unwrap();
        fs::create_dir(f.home.join("tasks")).unwrap();
        symlink(f.home.join("tasks"), &f.task).unwrap();
        f.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_refused(&bind_refusal(&f.home.join(entry), &f.home.join("tasks")));
    }

    let mut f = Launch::new();

    f.config["extraBindPaths"] = serde_json::json!([".local/share/first", ".local/state"]);
    f.assert_refused(&bind_refusal(&f.home.join(".local/state"), &f.task));
    assert!(!f.home.join(".local/share/first").exists());

    let mut f = Launch::new();

    f.config["extraBindPaths"] = serde_json::json!([".local/state/other"]);

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert!(
        property(&f.run_argv(), "BindPaths").contains(&format!(
            " {} ",
            f.home.join(".local/state/other").display()
        )),
        "{:?}",
        f.run_argv()
    );
}

#[test]
fn refuses_an_extra_path_at_a_path_the_jail_binds() {
    for (entry, bound) in [
        (".config", ".config/git"),
        (".config/git", ".config/git"),
        (".config/git/x", ".config/git"),
        (".cache/x", ".cache"),
        (".claude", ".claude"),
        (".nix-profile", ".nix-profile"),
        (".claude.json", ".claude.json"),
        (".local/state/nix", ".local/state/nix"),
        (".local/state/nix/profiles", ".local/state/nix"),
        (".local/state/claude-gateway", ".local/state/claude-gateway"),
        (
            ".local/state/claude-gateway-usage",
            ".local/state/claude-gateway-usage",
        ),
        (
            ".local/state/claude-gateway-stats",
            ".local/state/claude-gateway-stats",
        ),
        (
            ".local/state/claude-gateway-report",
            ".local/state/claude-gateway-report",
        ),
        (
            ".local/state/claude-gateway-limits",
            ".local/state/claude-gateway-limits",
        ),
        (".local/state/claude-gh", ".local/state/claude-gh"),
        (".local/state/claude-github", ".local/state/claude-github"),
        (
            ".local/state/claude-github/sock",
            ".local/state/claude-github",
        ),
        (".local/state/claude-paste", ".local/state/claude-paste"),
        (
            ".local/state/claude-review-tunnel",
            ".local/state/claude-review-tunnel",
        ),
    ] {
        let mut f = Launch::new();

        f.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_refused(&bind_refusal(&f.home.join(entry), &f.home.join(bound)));
        assert!(!f.home.join(".config").exists());
    }

    let mut f = Launch::new();

    f.config["extraBindPaths"] =
        serde_json::json!([".local/share/extra", ".config/other", ".cachex"]);

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert!(
        property(&f.run_argv(), "BindPaths").starts_with(&format!(
            "{repo} {home}/.cache/claude-jail:{home}/.cache {home}/.claude \
             {home}/.claude.json {guarded} {home}/.local/share/extra {home}/.config/other \
             {home}/.cachex ",
            repo = f.repo.display(),
            home = f.home.display(),
            guarded = f.writable_binds(&[&f.repo]),
        )),
        "{:?}",
        f.run_argv()
    );
}

#[test]
fn refuses_an_extra_path_that_overlaps_the_target_of_a_reserved_path() {
    for (link, target, entry, in_session) in [
        (
            ".local/state/claude-gh",
            Target::Dir("data/gh"),
            "data/gh",
            true,
        ),
        (
            ".local/state/claude-gh",
            Target::Dir("data/gh"),
            "data/gh/x",
            true,
        ),
        (
            ".local/state/claude-gh",
            Target::Dir("data/gh"),
            "data",
            true,
        ),
        (".nix-profile", Target::Dir("data/profile"), "data", true),
        (".config/git", Target::Dir("data/git"), "data", false),
        (".config/git", Target::Dir("data/git"), "data/git", false),
        (
            ".config/git/config",
            Target::File("data/gitconfig"),
            "data",
            false,
        ),
        (
            ".config/git/config",
            Target::RelativeFile("../../data/gitconfig"),
            "data",
            false,
        ),
        (".gitconfig", Target::File("data/gitconfig"), "data", false),
        (
            ".gitconfig",
            Target::Missing("data/gitconfig"),
            "data",
            false,
        ),
        (".claude-mem", Target::Dir("data/memory"), "data", false),
    ] {
        let refusal = |f: &Launch| bind_refusal(&f.home.join(entry), &f.home.join(link));
        let mut f = Launch::new();

        f.link(link, target);
        f.config["extraBindPaths"] = serde_json::json!([entry]);

        if in_session {
            f.assert_refused(&refusal(&f));
        } else {
            assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
        }

        let mut job = job::Fixture::new();

        job.launch.link(link, target);
        job.launch.config["extraBindPaths"] = serde_json::json!([entry]);
        job.assert_fails(
            refusal(&job.launch)
                .trim_start_matches("Fatal: ")
                .trim_end(),
        );
    }
}

#[test]
fn refuses_an_extra_path_at_the_projects_dir() {
    let launch = || {
        let mut f = Launch::new();
        let projects_dir = f.home.join("work/Code");

        fs::create_dir_all(&projects_dir).unwrap();
        f.config["projectsDir"] = serde_json::json!(projects_dir);

        (f, projects_dir)
    };

    for entry in ["work/Code", "work", "work/Code/x"] {
        let (mut f, projects_dir) = launch();

        f.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_refused(&bind_refusal(&f.home.join(entry), &projects_dir));
    }

    let (mut f, _) = launch();

    f.config["extraBindPaths"] = serde_json::json!(["work/other"]);

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    assert!(
        property(&f.run_argv(), "BindPaths")
            .contains(&format!(" {} ", f.home.join("work/other").display())),
        "{:?}",
        f.run_argv()
    );
}

#[test]
fn refuses_an_extra_path_that_is_the_root() {
    let mut f = Launch::new();
    let extra = f.home.join(".local/share/extra");

    fs::create_dir_all(&extra).unwrap();
    f.cwd = extra.clone();
    f.assert_refused(&format!(
        "{NOT_A_REPOSITORY}Fatal: {extra:?} and {extra:?} are the same file; each path may be \
         bound only once.\n"
    ));
}

fn phrase_refusal(dir: &Path, file: &Path) -> String {
    format!(
        "Fatal: refusing to launch, since the jail gets {dir:?}, which holds the phrase file \
         {file:?} or a part of the way to it.\n"
    )
}

#[test]
fn refuses_a_bind_that_holds_the_phrase_file() {
    for (file, bound) in [
        ("repo/phrase", "repo"),
        ("repo/sub/phrase", "repo"),
        (".cache/claude-jail/phrase", ".cache/claude-jail"),
        (".cache/phrase", ".cache"),
        (".claude/phrase", ".claude"),
        (".claude.json", ".claude.json"),
        (".config/git/phrase", ".config/git"),
        (".local/share/extra/phrase", ".local/share/extra"),
        (
            ".local/state/claude-gateway-report/phrase",
            ".local/state/claude-gateway-report",
        ),
        (".local/state/claude-gh/phrase", ".local/state/claude-gh"),
        (
            ".local/state/claude-paste/phrase",
            ".local/state/claude-paste",
        ),
        ("Code/other/phrase", "Code/other"),
        (
            ".local/state/claude-task/t/phrase",
            ".local/state/claude-task/t",
        ),
        (
            ".local/state/claude-task/t.out/a/phrase",
            ".local/state/claude-task/t.out/a",
        ),
    ] {
        let mut f = Launch::new();
        let file = f.home.join(file);
        let read_only = format!("{}:{}", f.other.display(), f.task.join("t").display());

        fs::create_dir_all(f.home.join(".config/git")).unwrap();
        f.cwd = f.repo.clone();
        f.config["gatewayReport"] = serde_json::json!(true);
        f.config["gh"] = serde_json::json!(true);
        f.config["unlockPhraseFile"] = serde_json::json!(file);
        f.set("CLAUDE_HOST_EXEC", Some("off"));
        f.set("CLAUDE_TASK_ROLE", Some("child"));
        f.set("CLAUDE_BIND_RO", Some(&read_only));
        f.set("CLAUDE_BIND_RW", f.task.join("t.out/a").to_str());
        f.assert_refused(&phrase_refusal(&f.home.join(bound), &file));
        assert!(f.helpers().is_empty());
    }

    let mut f = Launch::new();
    let file = Path::new("/run/claude-docker/phrase");

    f.config["unlockPhraseFile"] = serde_json::json!(file);
    f.assert_refused(&phrase_refusal(Path::new("/run/claude-docker"), file));
}

#[test]
fn follows_symlinks_to_the_phrase_file_and_to_a_bind() {
    let launch = |link: &str, target: &str, file: &str| {
        let mut f = Launch::new();

        for dir in [".config", "private"] {
            fs::create_dir(f.home.join(dir)).unwrap();
        }

        fs::create_dir(f.base.join("elsewhere")).unwrap();
        fs::write(f.repo.join("phrase"), "").unwrap();
        symlink(f.home.join(target), f.home.join(link)).unwrap();
        f.config["unlockPhraseFile"] = serde_json::json!(f.home.join(file));

        f
    };

    for (link, target, file) in [
        (".config/phrase", "repo/phrase", ".config/phrase"),
        (".config/dir", "repo", ".config/dir/phrase"),
    ] {
        let f = launch(link, target, file);

        f.assert_refused(&phrase_refusal(&f.repo, &f.home.join(file)));
    }

    let f = launch("repo/dir", "private", "repo/dir/phrase");

    f.assert_refused(&phrase_refusal(&f.repo, &f.repo.join("dir/phrase")));

    let f = launch(".config/dir", "repo/hop", ".config/dir/phrase");

    symlink(f.home.join("private"), f.repo.join("hop")).unwrap();
    f.assert_refused(&phrase_refusal(&f.repo, &f.home.join(".config/dir/phrase")));

    let f = launch(".nix-profile", "private", "private/phrase");

    f.assert_refused(&phrase_refusal(
        &f.home.join("private"),
        &f.home.join("private/phrase"),
    ));

    let f = launch(".config/dir", "../elsewhere", ".config/dir/phrase");

    f.assert_refused(&format!(
        "Fatal: refusing to launch, since the phrase file {:?} is neither below HOME nor below \
         /run, so the jail could read it.\n",
        f.base.join("elsewhere/phrase")
    ));
}

#[test]
fn refuses_a_symlink_to_the_phrase_file_that_does_not_resolve() {
    for target in ["../repo/gone", "gone", "dir"] {
        let mut f = Launch::new();
        let link = f.home.join(".config/dir");
        let file = link.join("phrase");

        fs::create_dir(f.home.join(".config")).unwrap();
        symlink(target, &link).unwrap();
        f.config["unlockPhraseFile"] = serde_json::json!(file);
        f.assert_refused(&format!(
            "Fatal: refusing to launch, since the symlink {link:?} on the way to the phrase \
             file {file:?} does not resolve.\n"
        ));
    }
}

#[test]
fn launches_with_a_phrase_file_that_no_bind_holds() {
    for file in [
        ".config/phrase",
        "repo-phrase",
        "missing/phrase",
        ".config/link/phrase",
        ".config/relative/phrase",
    ] {
        let mut f = Launch::new();

        fs::create_dir_all(f.home.join(".config/git")).unwrap();
        fs::create_dir(f.home.join("private")).unwrap();
        symlink(f.home.join("private"), f.home.join(".config/link")).unwrap();
        symlink(
            "../private/../.config/link",
            f.home.join(".config/relative"),
        )
        .unwrap();
        f.config["unlockPhraseFile"] = serde_json::json!(f.home.join(file));
        f.set("CLAUDE_SSH_AGENT", Some("off"));
        f.set("CLAUDE_HOST_EXEC", Some("off"));

        assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));
    }
}

fn runtime_refusal(path: &Path, runtime: &Path) -> String {
    format!(
        "Fatal: refusing to launch, since the jail gets {path:?}, which is, contains or lies \
         below the runtime directory {runtime:?}.\n"
    )
}

#[test]
fn refuses_a_root_that_overlaps_the_runtime_directory() {
    for below in [
        "",
        "claude-ssh/grants",
        "claude-host-exec",
        "claude-session",
        "claude-task/t",
        "claude-tmux",
        "other",
    ] {
        let mut f = Launch::new();

        fs::create_dir_all(f.runtime.join(below)).unwrap();
        f.cwd = fs::canonicalize(f.runtime.join(below)).unwrap();
        f.assert_refused(&format!(
            "{NOT_A_REPOSITORY}{}",
            runtime_refusal(&f.cwd, &f.runtime)
        ));
        assert!(f.helpers().is_empty(), "{:?}", f.helpers());
    }

    let mut f = Launch::new();
    let runtime = f.repo.join("run");

    f.set("XDG_RUNTIME_DIR", runtime.to_str());
    f.assert_refused(&runtime_refusal(&f.repo, &runtime));
}

#[test]
fn refuses_a_bind_that_overlaps_the_runtime_directory() {
    for entry in ["run", "run/claude-ssh"] {
        let mut f = Launch::new();
        let runtime = f.home.join("run");

        fs::create_dir(&runtime).unwrap();
        f.set("XDG_RUNTIME_DIR", runtime.to_str());
        f.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_refused(&runtime_refusal(&f.home.join(entry), &runtime));
        assert!(f.helpers().is_empty(), "{:?}", f.helpers());
    }

    for link in [".config/git", ".nix-profile"] {
        let f = Launch::new();
        let sockets = f.runtime.join("claude-ssh");

        fs::create_dir(&sockets).unwrap();
        fs::create_dir(f.home.join(".config")).unwrap();
        symlink(&sockets, f.home.join(link)).unwrap();
        f.assert_refused(&runtime_refusal(&sockets, &f.runtime));
    }
}

#[test]
fn holds_what_the_entries_of_the_home_directory_lead_to() {
    let f = Launch::new();
    let [git, profile] = [".config/git", ".nix-profile"].map(|name| f.home.join(name));
    let dotfiles = f.home.join("dotfiles");
    let assert_held = |targets: [&Path; 2]| {
        assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

        let held = checked(&f.run_argv());

        for (target, path) in targets.into_iter().zip([&git, &profile]) {
            let entry = format!("{}:{}", numbers(target), path.display());

            assert!(held.contains(&entry), "{entry}: {held:?}");
        }
    };

    fs::create_dir_all(&git).unwrap();
    symlink("/nix/store", &profile).unwrap();
    assert_held([&git, Path::new("/nix/store")]);

    fs::remove_dir_all(f.home.join(".config")).unwrap();
    fs::remove_file(&profile).unwrap();
    fs::create_dir_all(dotfiles.join("config/git")).unwrap();
    fs::create_dir(dotfiles.join("profile")).unwrap();
    symlink(dotfiles.join("config"), f.home.join(".config")).unwrap();
    symlink("dotfiles/profile", &profile).unwrap();
    assert_held([&dotfiles.join("config/git"), &dotfiles.join("profile")]);
}

#[test]
fn launches_from_the_git_configuration() {
    let mut f = Launch::new();
    let git = f.home.join(".config/git");

    fs::create_dir_all(&git).unwrap();
    f.cwd.clone_from(&git);
    f.assert_root(&git, NOT_A_REPOSITORY);
}

#[test]
fn refuses_the_configuration_directory_with_a_symlink_to_the_git_configuration() {
    let mut f = Launch::new();
    let config = f.home.join(".config");
    let git = f.home.join("dotfiles/git");

    fs::create_dir(&config).unwrap();
    fs::create_dir_all(&git).unwrap();
    symlink(&git, config.join("git")).unwrap();
    f.cwd.clone_from(&config);
    f.assert_refused(&format!(
        "{NOT_A_REPOSITORY}Fatal: {:?} is or passes through a symlink inside the session root, \
         which the jail could replace; launch from another directory.\n",
        config.join("git")
    ));
}

#[test]
fn launches_from_the_configuration_directory_with_the_git_configuration() {
    let mut f = Launch::new();
    let config = f.home.join(".config");
    let git = config.join("git");

    fs::create_dir_all(&git).unwrap();
    f.cwd.clone_from(&config);
    f.assert_root(&config, NOT_A_REPOSITORY);

    let argv = f.run_argv();
    let held = checked(&argv);

    assert!(property(&argv, "BindReadOnlyPaths").contains(&format!(" {} ", git.display())));
    assert!(
        held.contains(&format!("{}:{}", numbers(&git), git.display())),
        "{held:?}"
    );
}

#[test]
fn launches_when_the_git_configuration_is_a_symlink_to_a_bound_directory() {
    for target in ["repo", ".local/share/extra"] {
        let f = Launch::new();
        let git = f.home.join(".config/git");
        let target = f.home.join(target);

        fs::create_dir_all(&target).unwrap();
        fs::create_dir(f.home.join(".config")).unwrap();
        symlink(&target, &git).unwrap();
        f.assert_root(&f.repo, "");

        let argv = f.run_argv();
        let held = checked(&argv);

        assert!(property(&argv, "BindReadOnlyPaths").contains(&format!(" {} ", git.display())));

        for path in [&target, &git] {
            let entry = format!("{}:{}", numbers(&target), path.display());

            assert!(held.contains(&entry), "{entry}: {held:?}");
        }
    }
}
