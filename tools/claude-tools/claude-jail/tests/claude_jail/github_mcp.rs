use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use nix::sys::stat::{Mode, SFlag, mknod};

use crate::fixture::{FAKE_UNUSED, Launch, fake, property};
use crate::job;

// Its last two arguments are the session's socket and unit.
const FILTER: &str = r#"#!/bin/sh
while [ $# -gt 2 ]; do shift; done
ln "$XDG_RUNTIME_DIR/agent.sock" "$1"
exec sleep 600
"#;

/// A launch with the filter, as a plain session or in `role`.
fn launch(role: &'static str, host_exec: &str) -> Launch {
    let mut f = Launch::new();

    f.config["githubMcp"] = serde_json::json!(fake(&f.base, "github-filter", FILTER));
    f.set("CLAUDE_HOST_EXEC", Some(host_exec));
    f.set("CLAUDE_TASK_ROLE", Some(role));

    match role {
        "meta" => f.cwd = f.task.join("t"),
        "child" => {
            f.cwd.clone_from(&f.repo);
            f.set("CLAUDE_BIND_RO", f.task.join("t").to_str());
        }
        _ => {}
    }

    f
}

fn github_helpers(f: &Launch) -> Vec<String> {
    f.helpers()
        .into_iter()
        .map(|(_, argv)| argv)
        .filter(|argv| argv.contains("github"))
        .collect()
}

#[test]
fn every_session_gets_a_filter_that_knows_its_role() {
    for (role, host_exec, options) in [
        ("", "on", ""),
        ("", "off", ""),
        ("meta", "on", "--meta t "),
        ("meta", "off", "--meta t "),
        ("child", "off", "--child "),
    ] {
        let f = launch(role, host_exec);
        let case = format!("{role:?}, {host_exec}");

        assert_eq!(f.run().0, Some(7), "{case}: {}", f.read("stderr"));

        let argv = f.run_argv();
        let unit = property(&argv, "--unit");
        let rt = f.runtime.display();
        let sock = format!("{rt}/claude-github-mcp/{unit}.sock");

        assert_eq!(
            github_helpers(&f),
            [format!(
                "-t claude-github-mcp {base}/github-filter serve --server \
                 {rt}/claude-github-server.sock --proxy {}/.local/state/claude-github/sock \
                 --zenity {base}/zenity --tmux {} --prompt-timeout 60 {options}{sock} {unit}",
                f.home.display(),
                f.tmux.path().display(),
                base = f.base.display(),
            )],
            "{case}"
        );
        assert!(
            property(&argv, "BindPaths").ends_with(&format!(" {sock}")),
            "{case}: {argv:?}"
        );
        assert_eq!(property(&argv, "CLAUDE_GITHUB_MCP_SOCK"), sock, "{case}");
        assert_eq!(property(&argv, "CLAUDE_JAIL_UNIT"), unit, "{case}");
        assert!(
            !argv
                .iter()
                .any(|arg| arg.contains("claude-github-server") || arg.contains("state/claude-gi")),
            "{case}: {argv:?}"
        );
    }
}

#[test]
fn the_dialog_mode_gives_the_filter_no_tmux() {
    let mut f = launch("", "off");

    f.set("CLAUDE_PROMPT", Some("dialog"));

    assert_eq!(f.run().0, Some(7), "{}", f.read("stderr"));
    assert_eq!(github_helpers(&f).len(), 1);
    assert!(!github_helpers(&f)[0].contains("--tmux"));
}

#[test]
fn no_value_from_outside_replaces_the_socket_or_the_unit() {
    let names = ["CLAUDE_GITHUB_MCP_SOCK", "CLAUDE_JAIL_UNIT"];

    for enabled in [true, false] {
        let mut f = launch("", "off");

        if !enabled {
            f.config["githubMcp"] = serde_json::Value::Null;
        }

        for name in names {
            f.set(name, Some("/planted"));
            f.config["env"][name] = "/planted".into();
            f.config["presets"]["anthropic"]["env"][name] = "/planted".into();
        }

        f.config["passEnv"] = serde_json::json!(names);

        assert_eq!(f.run().0, Some(7), "{}", f.read("stderr"));

        let argv = f.run_argv();
        let unit = property(&argv, "--unit");
        let sock = if enabled {
            format!("{}/claude-github-mcp/{unit}.sock", f.runtime.display())
        } else {
            String::new()
        };

        // systemd-run keeps the last -E.
        for (name, value) in names.into_iter().zip([sock.as_str(), unit]) {
            let last = argv
                .iter()
                .rfind(|arg| arg.starts_with(&format!("{name}=")));

            assert_eq!(last, Some(&format!("{name}={value}")));
        }

        assert_eq!(github_helpers(&f).len(), usize::from(enabled));
        assert_eq!(
            property(&argv, "BindPaths").contains("claude-github-mcp"),
            enabled
        );
    }
}

#[test]
fn refuses_when_the_filter_does_not_start() {
    let mut f = launch("", "off");

    f.config["githubMcp"] = serde_json::json!(fake(&f.base, "broken-filter", FAKE_UNUSED));
    f.assert_refused(
        "Fatal: the GitHub filter did not start; see journalctl --user -t claude-github-mcp.\n",
    );
}

#[test]
fn refuses_a_proxy_directory_that_the_jail_sees() {
    for (role, target, exists) in [
        ("", "disk", true),
        ("", "disk", false),
        ("child", "home/Code/other/state", true),
    ] {
        let mut f = launch(role, "off");
        let state = f.home.join(".local/state/claude-github");
        let target = f.base.join(target);

        if exists {
            fs::create_dir(&target).unwrap();
        }

        if role == "child" {
            let list = [f.task.join("t"), f.other.clone()].map(|path| path.display().to_string());

            f.set("CLAUDE_BIND_RO", Some(&list.join(":")));
        }

        symlink(&target, &state).unwrap();
        f.assert_refused(&format!(
            "Fatal: refusing to launch, since {:?} leads to a place that the jail sees, so it \
             could reach the GitHub proxy past the filter.\n",
            state.join("sock")
        ));
        assert!(f.helpers().is_empty(), "{:?}", f.helpers());
    }
}

#[test]
fn a_job_is_refused_a_proxy_directory_that_it_sees() {
    for (enabled, exists) in [(true, true), (true, false), (false, true)] {
        let mut f = job::Fixture::new();
        let state = f.launch.home.join(".local/state/claude-github");
        let disk = f.launch.base.join("disk");

        if enabled {
            f.launch.config["githubMcp"] = "/store/github-filter".into();
        }

        if exists {
            fs::create_dir(&disk).unwrap();
        }

        symlink(&disk, &state).unwrap();

        if enabled {
            f.assert_fails(&format!(
                "refusing to launch, since {:?} leads to a place that the jail sees, so it could \
                 reach the GitHub proxy past the filter.",
                state.join("sock")
            ));
            assert!(f.launch.run_argv().is_empty());
        } else {
            assert_eq!(f.run(), (Some(0), String::new()));
        }
    }
}

#[test]
fn starts_with_a_proxy_directory_elsewhere_below_home() {
    let f = launch("", "off");
    let target = f.home.join("data");

    fs::create_dir(&target).unwrap();
    symlink(&target, f.home.join(".local/state/claude-github")).unwrap();

    assert_eq!(f.run().0, Some(7), "{}", f.read("stderr"));
    assert_eq!(github_helpers(&f).len(), 1);
}

/// A launch of a child session whose runtime directory `dir`, a path below home, holds the server's socket.
fn launch_with_server(dir: &str) -> Launch {
    let mut f = launch("child", "off");
    let runtime = f.home.join(dir);

    fs::create_dir_all(&runtime).unwrap();
    mknod(
        &runtime.join("claude-github-server.sock"),
        SFlag::S_IFSOCK,
        Mode::S_IRUSR | Mode::S_IWUSR,
        0,
    )
    .unwrap();
    f.set("XDG_RUNTIME_DIR", runtime.to_str());

    f
}

#[test]
fn no_bind_list_reaches_the_socket_of_the_server() {
    for (name, reason) in [
        ("CLAUDE_BIND_RO", "is not a directory"),
        (
            "CLAUDE_BIND_RW",
            "is not a task socket or a child's out directory",
        ),
    ] {
        let mut f = launch_with_server("run");
        let sock = f.home.join("run/claude-github-server.sock");

        f.set(name, sock.to_str());
        f.assert_refused(&format!("Fatal: {name} entry {sock:?} {reason}.\n"));
    }

    // Each entry fits its list, and only the runtime directory in it is refused.
    for (name, entry) in [
        ("CLAUDE_BIND_RO", "Code/other"),
        ("CLAUDE_BIND_RW", ".local/state/claude-task/t.out/a"),
    ] {
        let runtime = format!("{entry}/run");
        let mut f = launch_with_server(&runtime);
        let (entry, task) = (f.home.join(entry), f.task.join("t"));
        let list = [task.as_path(), &entry]
            .map(Path::to_str)
            .map(Option::unwrap);

        if name == "CLAUDE_BIND_RO" {
            f.set(name, Some(&list.join(":")));
        } else {
            f.set(name, entry.to_str());
        }

        f.assert_refused(&format!(
            "Fatal: refusing to launch, since the jail gets {entry:?}, which is, contains or lies \
             below the runtime directory {:?}.\n",
            f.home.join(runtime)
        ));
        assert!(f.helpers().is_empty(), "{:?}", f.helpers());
    }
}
