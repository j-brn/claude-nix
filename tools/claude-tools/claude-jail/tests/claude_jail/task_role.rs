use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use nix::sys::stat::{Mode, SFlag, mknod};

use crate::fixture::{Launch, NOT_A_REPOSITORY, property, sibling, without_projects_dir};

impl Launch {
    fn meta_broker(&mut self) -> (Vec<String>, String) {
        let task = self.task.join("t");
        let sock = self.task.join("t.sock");

        mknod(&sock, SFlag::S_IFSOCK, Mode::S_IRUSR | Mode::S_IWUSR, 0).unwrap();
        self.cwd.clone_from(&task);
        self.set("CLAUDE_SSH_AGENT", Some("off"));
        self.set("CLAUDE_HOST_EXEC", Some("on"));
        self.set("CLAUDE_TASK_ROLE", Some("meta"));
        self.set("CLAUDE_BIND_RW", sock.to_str());

        assert_eq!(
            self.run(),
            (Some(7), String::new()),
            "{}",
            self.read("stderr")
        );

        let argv = self.run_argv();
        let unit = property(&argv, "--unit");
        let host = format!("{}/claude-host-exec/{unit}.sock", self.runtime.display());
        let (home, task, sock) = (self.home.display(), task.display(), sock.display());

        assert_eq!(property(&argv, "CLAUDE_HOST_EXEC_SOCK"), host);

        (
            self.helpers().into_iter().map(|(_, argv)| argv).collect(),
            format!(
                "-t claude-host-exec {} serve --zenity {} --tmux {} --prompt-timeout 60 --bash \
                 /store/bash {} --meta t {host} {unit} {task} {task} {home}/.cache/claude-jail \
                 {home}/.claude {home}/.claude.json {} {home}/.local/share/extra {sock}",
                sibling("host-exec"),
                self.base.join("zenity").display(),
                self.tmux.path().display(),
                self.job_options(),
                self.writable_binds(&[]),
            ),
        )
    }
}

#[test]
fn refuses_a_child_with_the_host_broker() {
    let mut f = Launch::new();

    f.set("CLAUDE_HOST_EXEC", Some("on"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.assert_refused("Fatal: CLAUDE_HOST_EXEC must be off for a child session.\n");
}

#[test]
fn meta_gets_the_host_broker_rooted_at_the_task_directory() {
    let mut f = Launch::new();
    let out = f.task.join("t.out");

    f.set(
        "CLAUDE_BIND_RO",
        Some(&format!("{}:{}", f.other.display(), out.display())),
    );

    let (helpers, broker) = f.meta_broker();

    assert_eq!(
        helpers,
        [format!("{broker} {} {}", f.other.display(), out.display())]
    );
}

#[test]
fn meta_in_a_discovery_task_passes_the_projects_directory_to_the_host_broker() {
    let mut f = Launch::new();
    let out = f.task.join("t.out");
    let code = f.home.join("Code");

    f.set("CLAUDE_BIND_RO", out.to_str());
    f.set("CLAUDE_TASK_PROJECTS", code.to_str());

    let (helpers, broker) = f.meta_broker();

    assert_eq!(
        helpers,
        [format!("{broker} {} {}", out.display(), code.display())]
    );
}

#[test]
fn meta_without_read_only_binds_gives_the_host_broker_no_extra_roots() {
    let mut f = Launch::new();
    let (helpers, broker) = f.meta_broker();

    assert_eq!(helpers, [broker]);
}

#[test]
fn refuses_a_meta_launch_from_a_task_directory_holding_git() {
    type Plant = fn(&Launch, &Path);

    let cases: [(Plant, &str); 5] = [
        (|_, git| fs::create_dir(git).unwrap(), "on"),
        (
            |_, git| fs::write(git, "gitdir: /elsewhere\n").unwrap(),
            "on",
        ),
        (|f, git| symlink(f.other.join(".git"), git).unwrap(), "on"),
        (
            |_, git| symlink(git.with_file_name("missing"), git).unwrap(),
            "on",
        ),
        (|_, git| fs::create_dir(git).unwrap(), "off"),
    ];

    for (plant, host_exec) in cases {
        let mut f = Launch::new();
        let task = f.task.join("t");
        let git = task.join(".git");

        plant(&f, &git);
        f.cwd.clone_from(&task);
        f.set("CLAUDE_HOST_EXEC", Some(host_exec));
        f.set("CLAUDE_TASK_ROLE", Some("meta"));
        f.assert_refused(&format!(
            "Fatal: refusing to launch the meta orchestrator from {task:?}, since it holds \
             {git:?}: claude-meta creates none, and host git run there would follow its \
             configuration; inspect and remove it, then launch again.\n"
        ));
        assert!(f.helpers().is_empty(), "{:?}", f.helpers());
    }
}

#[test]
fn refuses_a_meta_root_the_host_prompt_cannot_show() {
    for name in ["a,b", "a\nb"] {
        let mut f = Launch::new();
        let repo = f.home.join("Code").join(name);

        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/HEAD"), "").unwrap();
        f.cwd = f.task.join("t");
        f.set("CLAUDE_HOST_EXEC", Some("on"));
        f.set("CLAUDE_TASK_ROLE", Some("meta"));
        f.set("CLAUDE_BIND_RO", repo.to_str());
        f.assert_refused(&format!(
            "Fatal: refusing to launch the meta orchestrator: {repo:?} would be listed in host \
             prompts and holds a character other than printable ASCII, or a comma.\n"
        ));
        assert!(f.helpers().is_empty(), "{:?}", f.helpers());
    }
}

#[test]
fn refuses_a_child_outside_its_root() {
    let mut f = Launch::new();

    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.assert_refused(&format!(
        "Fatal: a child session must start in the root of its repository; the root found is \
         {:?} and the current directory is {:?}.\n",
        f.repo, f.cwd
    ));
}

#[test]
fn refuses_meta_outside_the_task_root() {
    let cwds: [fn(&Launch) -> PathBuf; 4] = [
        |f| f.repo.clone(),
        |f| f.task.clone(),
        |f| f.task.join("t.out"),
        |f| f.task.join("t.out/a"),
    ];

    for cwd in cwds {
        let mut f = Launch::new();

        f.cwd = cwd(&f);
        f.set("CLAUDE_HOST_EXEC", Some("off"));
        f.set("CLAUDE_TASK_ROLE", Some("meta"));
        f.assert_refused(&meta_refusal(&f.cwd));
    }
}

fn meta_refusal(cwd: &Path) -> String {
    format!(
        "Fatal: the meta orchestrator must start in a task directory directly below the task \
         root, and {cwd:?} is not one.\n"
    )
}

#[test]
fn refuses_bind_lists_without_a_role() {
    for name in ["CLAUDE_BIND_RO", "CLAUDE_BIND_RW"] {
        let mut f = Launch::new();

        f.set(name, Some("/nix"));
        f.assert_refused("Fatal: CLAUDE_BIND_RO and CLAUDE_BIND_RW need CLAUDE_TASK_ROLE.\n");
    }
}

#[test]
fn refuses_task_inputs_without_projects_dir() {
    let mut f = Launch::new();

    without_projects_dir(&mut f);
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.assert_refused(
        "Fatal: CLAUDE_TASK_ROLE needs projectsDir in the launcher's configuration.\n",
    );
}

#[test]
fn refuses_task_inputs_without_a_task_root() {
    let mut f = Launch::new();

    fs::remove_dir_all(&f.task).unwrap();
    f.cwd = f.repo.clone();
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.set("CLAUDE_BIND_RW", f.other.clone().to_str());
    f.assert_refused(&format!(
        "Fatal: CLAUDE_BIND_RW entry {:?} is not a task socket or a child's out directory.\n",
        f.other
    ));
}

#[test]
fn refuses_a_root_at_the_task_root() {
    for (role, cwd) in [
        ("", ".local/state/claude-task"),
        ("", ".local/state"),
        ("", ".local/state/claude-task/t"),
        ("child", ".local/state/claude-task/t.out/a"),
    ] {
        let mut f = Launch::new();

        f.cwd = f.home.join(cwd);
        f.set("CLAUDE_HOST_EXEC", Some("off"));
        f.set("CLAUDE_TASK_ROLE", Some(role));
        f.assert_refused(&format!(
            "{NOT_A_REPOSITORY}Fatal: refusing to launch from {:?}, since it is, contains or \
             lies below the task root {:?}.\n",
            f.cwd, f.task
        ));
    }
}

#[test]
fn a_child_session_signs_without_a_prompt_unless_the_agent_is_off() {
    // The variable, the configured mode, and the mode of a session the user or the meta
    // orchestrator runs and of a child session.
    let cases = [
        (None, "confirm", "confirm", "auto"),
        (None, "auto", "auto", "auto"),
        (None, "off", "off", "off"),
        (Some(""), "confirm", "confirm", "auto"),
        (Some(""), "auto", "auto", "auto"),
        (Some(""), "off", "off", "off"),
        (Some("confirm"), "confirm", "confirm", "auto"),
        (Some("confirm"), "auto", "confirm", "auto"),
        (Some("confirm"), "off", "confirm", "auto"),
        (Some("auto"), "confirm", "auto", "auto"),
        (Some("auto"), "auto", "auto", "auto"),
        (Some("auto"), "off", "auto", "auto"),
        (Some("off"), "confirm", "off", "off"),
        (Some("off"), "auto", "off", "off"),
        (Some("off"), "off", "off", "off"),
    ];

    for (variable, configured, own, child) in cases {
        for (role, mode) in [("", own), ("meta", own), ("child", child)] {
            let mut f = Launch::new();

            f.config["sshAgentMode"] = configured.into();
            f.set("CLAUDE_SSH_AGENT", variable);
            f.set("CLAUDE_HOST_EXEC", Some("off"));
            f.set("CLAUDE_TASK_ROLE", Some(role));

            if role == "meta" {
                f.cwd = f.task.join("t");
            } else {
                f.cwd = f.repo.clone();
            }

            if role == "child" {
                f.set("CLAUDE_BIND_RO", f.task.join("t").to_str());
            }

            let case = format!("{variable:?}, {configured}, {role:?}");

            assert_eq!(f.run().0, Some(7), "{case}: {}", f.read("stderr"));

            let helpers = f.read("cat.log");
            let started = ["confirm", "auto"]
                .into_iter()
                .find(|mode| helpers.contains(&format!(" {mode} {}/", f.runtime.display())));

            assert_eq!(started.unwrap_or("off"), mode, "{case}: {helpers}");
            assert_eq!(helpers.is_empty(), mode == "off", "{case}: {helpers}");
            assert_eq!(
                property(&f.run_argv(), "CLAUDE_SSH_AGENT_MODE"),
                mode,
                "{case}"
            );
        }
    }
}
