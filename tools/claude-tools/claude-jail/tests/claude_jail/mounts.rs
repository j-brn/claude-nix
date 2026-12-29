use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use crate::fixture::{Launch, NOT_A_REPOSITORY, property};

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
