use std::os::unix::fs::symlink;
use std::{env, fs};

use test_support::bash;

use crate::fixture::{Broker, run};

#[test]
fn path_drops_jail_writable_entries() {
    let path = env::var("PATH").unwrap();
    let kept: Vec<&str> = path.split(':').filter(|dir| dir.starts_with('/')).collect();
    let b = Broker::spawn(&bash(), |base, command| {
        symlink(base.join("root"), base.join("other/to-root")).unwrap();
        let planted = [
            format!("{}/root/bin", base.display()),
            format!("{}/extra/bin", base.display()),
            format!("{}/other/to-root/bin", base.display()),
            String::new(),
            "relative".into(),
        ];

        command.env("PATH", format!("{}:{}", planted.join(":"), kept.join(":")));
    });

    assert_eq!(
        b.host_run("echo \"$PATH\""),
        run(0, &format!("{}\n", kept.join(":")), "")
    );
}

#[test]
fn env_drops_jail_writable_values() {
    let b = Broker::spawn(&bash(), |base, command| {
        let root = base.join("root");
        fs::write(root.join("env.sh"), "echo planted\n").unwrap();
        command
            .env("BASH_ENV", root.join("env.sh"))
            .env("PYTHONPATH", format!("/usr:{}/x", root.display()))
            .env("NODE_PATH", base.join("extra/lib"))
            .env("LD_LIBRARY_PATH", "/usr/lib:")
            .env("PERL5LIB", ".:/usr")
            .env("NAMED", format!("name={}/x", root.display()))
            .env("SPACED", format!("/usr {}/x", root.display()))
            .env("REL_DOT", "./rel")
            .env("REL_SLASH", "rel/x")
            .env("EMPTY_ENTRY", "/usr::/usr")
            .env("PLAIN", "1")
            .env("HOST_EXEC_KEEP", "kept")
            .env("HOST_EXEC_EMPTY", "")
            .env("LANG", "C.UTF-8");
    });
    let cmd = r#"for v in BASH_ENV PYTHONPATH NODE_PATH LD_LIBRARY_PATH PERL5LIB NAMED SPACED REL_DOT REL_SLASH EMPTY_ENTRY; do echo "${!v-unset}"; done; echo "$HOST_EXEC_KEEP ${HOST_EXEC_EMPTY-unset}. $LANG $PLAIN""#;

    assert_eq!(
        b.host_run(cmd),
        run(
            0,
            &format!("{}kept . C.UTF-8 1\n", "unset\n".repeat(10)),
            ""
        )
    );
}

#[test]
fn env_drops_ld_variables_that_name_no_writable_path() {
    let b = Broker::spawn(&bash(), |_, command| {
        command
            .env("LD_PRELOAD", "/none")
            .env("LD_LIBRARY_PATH", "/none")
            .env("CLAUDE_JAIL_PASS_LD_PRELOAD", "/none");
    });
    let cmd = r#"echo "${LD_PRELOAD-unset} ${LD_LIBRARY_PATH-unset} ${CLAUDE_JAIL_PASS_LD_PRELOAD-unset}""#;

    assert_eq!(b.host_run(cmd), run(0, "unset unset unset\n", ""));
}

#[test]
fn env_drops_task_variables() {
    let b = Broker::spawn(&bash(), |_, command| {
        command
            .env("CLAUDE_TASK_ROLE", "meta")
            .env("CLAUDE_TASK_DIR", "t")
            .env("CLAUDE_TASK_X", "1")
            .env("CLAUDE_BIND_RO", "ro")
            .env("CLAUDE_BIND_RW", "rw")
            .env("CLAUDE_HANDOFF_DIR", "h")
            .env("CLAUDE_HANDOFF_FILE", "f")
            .env("CLAUDE_HOST_EXEC", "on")
            .env("CLAUDE_TASKS", "1");
    });
    let cmd = r#"for v in CLAUDE_TASK_ROLE CLAUDE_TASK_DIR CLAUDE_TASK_X CLAUDE_BIND_RO CLAUDE_BIND_RW CLAUDE_HANDOFF_DIR CLAUDE_HANDOFF_FILE; do echo "${!v-unset}"; done; echo "$CLAUDE_HOST_EXEC $CLAUDE_TASKS""#;

    assert_eq!(
        b.host_run(cmd),
        run(0, &format!("{}on 1\n", "unset\n".repeat(7)), "")
    );
}

#[test]
fn meta_broker_drops_values_below_a_listed_root() {
    let path = env::var("PATH").unwrap();
    let kept: Vec<&str> = path.split(':').filter(|dir| dir.starts_with('/')).collect();
    let b = Broker::spawn(&bash(), |base, command| {
        let other = base.join("other");

        command
            .arg("--meta")
            .arg("t")
            .arg(&other)
            .env(
                "PATH",
                format!("{}/bin:{}", other.display(), kept.join(":")),
            )
            .env("NODE_PATH", other.join("lib"));
    });

    assert_eq!(
        b.host_run("echo \"$PATH ${NODE_PATH-unset}\""),
        run(0, &format!("{} unset\n", kept.join(":")), "")
    );
}
