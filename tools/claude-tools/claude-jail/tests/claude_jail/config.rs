use crate::fixture::{FAKE_UNUSED, Launch, fake, property, sibling};

#[test]
fn uses_the_configured_modes_and_prompt_timeout() {
    let mut f = Launch::new();

    f.config["sshAgentMode"] = serde_json::json!("auto");
    f.config["hostExecMode"] = serde_json::json!("off");
    f.config["promptTimeout"] = serde_json::json!(15);
    f.config["sshAgentUnlock"] = serde_json::json!("/store/unlock");

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();
    let unit = property(&argv, "--unit");
    let helpers: Vec<String> = f.helpers().into_iter().map(|(_, argv)| argv).collect();

    assert_eq!(helpers.len(), 1, "{helpers:?}");
    assert!(
        helpers[0].starts_with(&format!(
            "-t claude-ssh-agent {} --zenity {} --tmux {} --prompt-timeout 15 --known-hosts {} \
             --push-grant {}/claude-ssh/grants/{unit} --push-grant-owner --unlock /store/unlock \
             auto ",
            sibling("ssh-filter"),
            f.base.join("zenity").display(),
            f.tmux.path().display(),
            f.base.join("known_hosts").display(),
            f.runtime.display(),
        )),
        "{helpers:?}"
    );
    assert_eq!(property(&argv, "CLAUDE_HOST_EXEC_SOCK"), "");
}

/// The command line of the one helper that a launch with `modes` starts, which is a stand-in.
fn helper_argv(unlock: bool, phrase: bool, modes: [(&'static str, &str); 2]) -> String {
    let mut f = Launch::new();
    let unused = serde_json::json!(fake(&f.base, "helper", FAKE_UNUSED));

    f.config["sshFilter"] = unused.clone();
    f.config["hostExec"] = unused;

    if unlock {
        f.config["sshAgentUnlock"] = serde_json::json!("/store/unlock");
    }

    if phrase {
        f.config["unlockPhraseFile"] = serde_json::json!(f.home.join(".config/phrase"));
    }

    for (name, mode) in modes {
        f.set(name, Some(mode));
    }

    assert_eq!(f.run().0, Some(2), "{}", f.read("stderr"));

    let helpers = f.helpers();

    assert_eq!(helpers.len(), 1, "{helpers:?}");

    helpers[0].1.replace(f.home.to_str().unwrap(), "~")
}

#[test]
fn only_a_phrase_file_gives_the_helpers_the_unlock_screen() {
    let filter = [("CLAUDE_SSH_AGENT", "auto"), ("CLAUDE_HOST_EXEC", "off")];
    let broker = [("CLAUDE_SSH_AGENT", "off"), ("CLAUDE_HOST_EXEC", "on")];
    let screen = " --unlock /store/unlock --unlock-phrase ~/.config/phrase ";

    for modes in [filter, broker] {
        let argv = helper_argv(true, true, modes);

        assert_eq!(argv.matches(screen).count(), 1, "{argv}");
        assert_eq!(argv.matches("--unlock").count(), 2, "{argv}");

        let argv = helper_argv(false, true, modes);

        assert!(!argv.contains("--unlock"), "{argv}");
    }

    let argv = helper_argv(true, false, filter);

    assert!(argv.contains(" --unlock /store/unlock auto "), "{argv}");

    let argv = helper_argv(true, false, broker);

    assert!(!argv.contains("--unlock"), "{argv}");
}

#[test]
fn settings_override_the_configured_modes() {
    let mut f = Launch::new();

    f.config["sshAgentMode"] = serde_json::json!("off");
    f.config["hostExecMode"] = serde_json::json!("off");
    f.set("CLAUDE_SSH_AGENT", Some("auto"));
    f.set("CLAUDE_HOST_EXEC", Some("on"));

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let helpers: Vec<String> = f.helpers().into_iter().map(|(_, argv)| argv).collect();

    assert_eq!(helpers.len(), 2, "{helpers:?}");
    assert!(helpers[0].contains(" auto "), "{helpers:?}");
    assert!(
        helpers[1].starts_with(&format!(
            "-t claude-host-exec {} serve ",
            sibling("host-exec")
        )),
        "{helpers:?}"
    );
}

fn https_fetch(f: &mut Launch) {
    f.config["httpsFetch"] = serde_json::json!({
        "always": [{ "key": "url.https://unlisted/.insteadOf", "value": "git@unlisted:" }],
        "withoutRelay": [{ "key": "url.https://listed/.insteadOf", "value": "git@listed:" }],
    });
}

fn git_variables(argv: &[String]) -> Vec<&str> {
    argv.iter()
        .map(String::as_str)
        .filter(|arg| arg.starts_with("GIT_") || arg.starts_with("CLAUDE_SSH_FETCH"))
        .collect()
}

#[test]
fn the_relay_gets_its_socket_and_the_jail_its_variables() {
    let mut f = Launch::new();

    https_fetch(&mut f);
    f.config["sshFetchMode"] = serde_json::json!("relay");
    f.set("CLAUDE_SSH_FETCH", Some(""));
    f.config["passEnv"] = serde_json::json!(["JAIL_PASSED", "CLAUDE_SSH_FETCH_SOCK"]);
    f.set("CLAUDE_SSH_FETCH_SOCK", Some("/tmp/passed.sock"));
    f.config["env"] = serde_json::json!({
        "JAIL_SET": "1",
        "GIT_CONFIG_VALUE_0": "own",
        "GIT_SSH_COMMAND": "ssh",
    });
    f.config["presets"]["anthropic"]["env"] =
        serde_json::json!({ "CLAUDE_SSH_FETCH_SOCK": "/tmp/preset.sock" });

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();
    let (repo, rt) = (f.repo.display(), f.runtime.display());
    let unit = property(&argv, "--unit");
    let agent = format!("{rt}/claude-ssh/{unit}.sock");
    let fetch = format!("{rt}/claude-ssh/{unit}-fetch.sock");
    let host = format!("{rt}/claude-host-exec/{unit}.sock");
    let helpers: Vec<String> = f.helpers().into_iter().map(|(_, argv)| argv).collect();

    assert!(
        property(&argv, "BindPaths").ends_with(&format!(" {agent} {fetch} {host}")),
        "{argv:?}"
    );
    assert_eq!(
        git_variables(&argv),
        [
            "CLAUDE_SSH_FETCH_SOCK=/tmp/passed.sock",
            "GIT_CONFIG_COUNT=1",
            "GIT_CONFIG_KEY_0=url.https://unlisted/.insteadOf",
            "GIT_CONFIG_VALUE_0=git@unlisted:",
            "GIT_TERMINAL_PROMPT=0",
            // systemd-run keeps the last -E: config.env beats a rule, the launcher beats
            // config.env, the preset and the passed variables.
            "GIT_CONFIG_VALUE_0=own",
            "GIT_SSH_COMMAND=ssh",
            "CLAUDE_SSH_FETCH_SOCK=/tmp/preset.sock",
            "GIT_SSH_COMMAND=/store/claude-git-ssh",
            "GIT_SSH_VARIANT=ssh",
            &format!("CLAUDE_SSH_FETCH_SOCK={fetch}"),
        ]
    );
    assert_eq!(helpers.len(), 2, "{helpers:?}");
    assert_eq!(
        helpers[0],
        format!(
            "-t claude-ssh-agent {} --zenity {} --tmux {} --prompt-timeout 60 --known-hosts {} \
             --push-grant {rt}/claude-ssh/grants/{unit} --push-grant-owner --relay {fetch} \
             --ssh /store/ssh --ssh-config /store/ssh_config confirm {agent} {} {unit} {repo}",
            sibling("ssh-filter"),
            f.base.join("zenity").display(),
            f.tmux.path().display(),
            f.base.join("known_hosts").display(),
            f.runtime.join("agent.sock").display(),
        )
    );
    assert!(
        helpers[1].ends_with(&format!(" {agent} {fetch}")),
        "{helpers:?}"
    );
}

#[test]
fn without_the_relay_no_socket_or_variable_turns_it_on() {
    let variants: [fn(&mut Launch); 4] = [
        |_| {},
        |f| {
            f.config["sshFetchMode"] = serde_json::json!("relay");
            f.set("CLAUDE_SSH_FETCH", Some("prompt"));
        },
        |f| {
            f.set("CLAUDE_SSH_FETCH", Some("relay"));
            f.set("CLAUDE_SSH_AGENT", Some("off"));
        },
        |f| {
            f.set("CLAUDE_SSH_FETCH", Some("relay"));
            f.set("SSH_AUTH_SOCK", None);
        },
    ];

    for (name, variant) in variants.into_iter().enumerate() {
        let mut f = Launch::new();

        https_fetch(&mut f);
        variant(&mut f);

        assert_eq!(f.run().0, Some(7), "{name}: {}", f.read("stderr"));

        let argv = f.run_argv();
        let helpers = f.read("cat.log");

        assert_eq!(
            git_variables(&argv),
            [
                "GIT_CONFIG_COUNT=2",
                "GIT_CONFIG_KEY_0=url.https://unlisted/.insteadOf",
                "GIT_CONFIG_VALUE_0=git@unlisted:",
                "GIT_CONFIG_KEY_1=url.https://listed/.insteadOf",
                "GIT_CONFIG_VALUE_1=git@listed:",
                "GIT_TERMINAL_PROMPT=0",
            ],
            "{name}"
        );
        assert!(
            !property(&argv, "BindPaths").contains("-fetch.sock"),
            "{name}"
        );
        assert!(!helpers.contains("--relay"), "{name}: {helpers}");
        assert!(!helpers.contains("--ssh "), "{name}: {helpers}");
    }
}

#[test]
fn the_environment_turns_the_relay_on_for_one_launch() {
    let mut f = Launch::new();

    f.set("CLAUDE_SSH_FETCH", Some("relay"));

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();

    assert!(f.read("cat.log").contains(" --relay "));
    assert_eq!(property(&argv, "GIT_SSH_VARIANT"), "ssh");
    // An empty httpsFetch sets no git configuration and leaves git's prompt alone.
    assert_eq!(
        git_variables(&argv),
        [
            "GIT_SSH_COMMAND=/store/claude-git-ssh",
            "GIT_SSH_VARIANT=ssh",
            &format!(
                "CLAUDE_SSH_FETCH_SOCK={}/claude-ssh/{}-fetch.sock",
                f.runtime.display(),
                property(&argv, "--unit")
            ),
        ]
    );
}

#[test]
fn refuses_an_unknown_configured_fetch_mode() {
    let mut f = Launch::new();

    f.config["sshFetchMode"] = serde_json::json!("auto");
    f.assert_refused("Fatal: CLAUDE_SSH_FETCH or sshFetchMode must be prompt or relay.\n");
}

#[test]
fn refuses_unknown_settings() {
    for (name, value, message) in [
        (
            "CLAUDE_SSH_AGENT",
            "yes",
            "CLAUDE_SSH_AGENT or sshAgentMode must be confirm, auto or off.",
        ),
        (
            "CLAUDE_SSH_FETCH",
            "on",
            "CLAUDE_SSH_FETCH or sshFetchMode must be prompt or relay.",
        ),
        (
            "CLAUDE_HOST_EXEC",
            "1",
            "CLAUDE_HOST_EXEC or hostExecMode must be on or off.",
        ),
        (
            "CLAUDE_GATEWAY",
            "on",
            "CLAUDE_GATEWAY must be 0, 1 or unset.",
        ),
        ("CLAUDE_GPU", "on", "CLAUDE_GPU must be 0, 1 or unset."),
        (
            "CLAUDE_TASK_ROLE",
            "parent",
            "CLAUDE_TASK_ROLE must be meta, child or unset.",
        ),
        (
            "CLAUDE_PROMPT",
            "bogus",
            "CLAUDE_PROMPT or promptMode must be terminal or dialog.",
        ),
    ] {
        let mut f = Launch::new();

        f.set(name, Some(value));
        f.assert_refused(&format!("Fatal: {message}\n"));
    }
}

#[test]
fn without_the_gpu_the_jail_gets_no_device_node() {
    for gpu in [None, Some(""), Some("0")] {
        let mut f = Launch::new();

        f.set("CLAUDE_GPU", gpu);

        assert_eq!(f.run().0, Some(7), "{gpu:?}: {}", f.read("stderr"));

        let argv = f.run_argv();

        assert!(
            !argv
                .iter()
                .any(|arg| arg.contains("nvidia") || arg.contains("CUDA") || arg.contains("GPU")),
            "{gpu:?}: {argv:?}"
        );
    }
}

#[test]
fn refuses_a_zero_prompt_timeout() {
    let mut f = Launch::new();

    f.config["promptTimeout"] = serde_json::json!(0);

    assert_eq!(f.run(), (Some(1), String::new()));
    let stderr = f.read("stderr");

    assert!(
        stderr.starts_with(&format!(
            "claude-jail: {}: invalid value: integer `0`, expected a nonzero u32 at line 1 column ",
            f.base.join("config.json").display()
        )),
        "{stderr}"
    );
    assert!(f.run_argv().is_empty());
}
