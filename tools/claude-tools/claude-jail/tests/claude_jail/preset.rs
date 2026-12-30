use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::thread;

use crate::fixture::{Launch, checked, numbers, property};

const PRESET_CLASH: &str = "Fatal: CLAUDE_GATEWAY=1 and the hetzner preset route through the \
                            gateway to different upstream accounts; set CLAUDE_GATEWAY=0 or \
                            unset CLAUDE_PRESET.\n";

#[test]
fn skips_the_gateway_unless_enabled() {
    for value in [None, Some(""), Some("0")] {
        let mut f = Launch::new();

        f.set("CLAUDE_GATEWAY", value);
        assert_skips_the_gateway(&f, &format!("{value:?}"));
    }
}

fn assert_skips_the_gateway(f: &Launch, case: &str) {
    assert_eq!(
        f.run(),
        (Some(7), String::new()),
        "{case}: {}",
        f.read("stderr")
    );
    assert!(
        !f.run_argv()
            .iter()
            .any(|arg| arg.contains("CLAUDE_GATEWAY_KEY_FILE")),
        "{case}"
    );
    assert!(
        !f.read("systemctl.log").contains("claude-gateway"),
        "{case}"
    );
}

#[test]
fn refuses_the_gateway_without_its_key() {
    let mut f = Launch::new();

    f.set("CLAUDE_GATEWAY", Some("1"));
    f.assert_refused(
        "Fatal: no gateway key; run claude-gateway login outside the jail; \
         or set CLAUDE_GATEWAY=0 to use the org login.\n",
    );
}

#[test]
fn refuses_the_gateway_without_a_claude_account() {
    type Plant = fn(&Path);

    let cases: [(&str, Plant); 5] = [
        ("no directory", |_| ()),
        ("an empty directory", |auth| fs::create_dir(auth).unwrap()),
        ("another provider", |auth| {
            fs::create_dir(auth).unwrap();
            fs::write(auth.join("codex-a@example.com.json"), "{}").unwrap();
        }),
        ("another file type", |auth| {
            fs::create_dir(auth).unwrap();
            fs::write(auth.join("claude-a@example.com.json.tmp"), "{}").unwrap();
        }),
        ("a directory", |auth| {
            fs::create_dir_all(auth.join("claude-a@example.com.json")).unwrap();
        }),
    ];

    for (case, plant) in cases {
        for (default, value) in [(false, Some("1")), (true, None)] {
            let mut f = Launch::new();

            serve_gateway(&mut f);
            plant(&f.home.join(".local/state/claude-gateway/auth"));
            f.config["gatewayDefault"] = default.into();
            f.set("CLAUDE_GATEWAY", value);
            f.assert_refused(
                "Fatal: no Claude account is signed in to claude-gateway; run claude-gateway \
                 login outside the jail; or set CLAUDE_GATEWAY=0 to use the org login.\n",
            );
            assert!(
                !f.read("systemctl.log").contains("claude-gateway"),
                "{case}"
            );
        }
    }
}

fn add_claude_account(f: &Launch) {
    let auth = f.home.join(".local/state/claude-gateway/auth");

    fs::create_dir_all(&auth).unwrap();
    fs::write(auth.join("claude-0f00ba11-a@example.com.json"), "{}").unwrap();
}

fn serve_gateway(f: &mut Launch) -> u16 {
    let gateway = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = gateway.local_addr().unwrap().port();
    let key = f.home.join(".local/state/claude-gateway/api-key");

    thread::spawn(move || {
        for mut stream in gateway.incoming().flatten() {
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        }
    });
    fs::create_dir_all(key.parent().unwrap()).unwrap();
    fs::write(&key, "k").unwrap();
    f.config["gatewayPort"] = port.into();

    port
}

fn assert_routes_through_the_gateway(f: &Launch, port: u16) -> Vec<String> {
    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let argv = f.run_argv();
    let key = f.home.join(".local/state/claude-gateway/api-key");

    assert!(
        f.read("systemctl.log")
            .contains("--user start claude-gateway\n")
    );
    assert_eq!(
        property(&argv, "ANTHROPIC_BASE_URL"),
        format!("http://127.0.0.1:{port}")
    );
    assert_eq!(
        property(&argv, "CLAUDE_GATEWAY_KEY_FILE"),
        key.display().to_string()
    );
    assert!(
        property(&argv, "BindReadOnlyPaths").contains(&format!(" {} ", key.display())),
        "{argv:?}"
    );
    assert!(checked(&argv).contains(&format!("{}:{}", numbers(&key), key.display())));

    argv
}

#[test]
fn refuses_a_gateway_key_that_is_not_a_file_of_its_own() {
    type Plant = fn(&Path, &Path);

    let cases: [(&str, Plant); 4] = [
        ("a link", |secret, key| symlink(secret, key).unwrap()),
        ("a dangling link", |secret, key| {
            symlink(secret.with_file_name("none"), key).unwrap();
        }),
        ("a hard link", |secret, key| {
            fs::hard_link(secret, key).unwrap();
        }),
        ("a directory", |_, key| fs::create_dir(key).unwrap()),
    ];

    for (case, plant) in cases {
        eprintln!("{case}");

        let mut f = Launch::new();

        serve_gateway(&mut f);
        add_claude_account(&f);

        let key = f.home.join(".local/state/claude-gateway/api-key");
        let secret = f.home.join("secret");

        fs::write(&secret, "s").unwrap();
        fs::remove_file(&key).unwrap();
        plant(&secret, &key);
        f.set("CLAUDE_GATEWAY", Some("1"));
        f.assert_refused(&format!(
            "Fatal: {key:?} is a symlink, was replaced while it was checked, or is not a file \
             with a single link owned by you.\n"
        ));
    }
}

#[test]
fn routes_through_the_gateway_once_it_answers() {
    let mut f = Launch::new();
    let port = serve_gateway(&mut f);

    add_claude_account(&f);
    f.set("CLAUDE_GATEWAY", Some("1"));
    assert_routes_through_the_gateway(&f, port);
}

#[test]
fn takes_the_gateway_key_below_a_linked_state_directory() {
    let mut f = Launch::new();
    let port = serve_gateway(&mut f);
    let state = f.home.join(".local/state/claude-gateway");

    add_claude_account(&f);
    fs::rename(&state, f.home.join("state")).unwrap();
    symlink(f.home.join("state"), &state).unwrap();
    f.set("CLAUDE_GATEWAY", Some("1"));
    assert_routes_through_the_gateway(&f, port);
}

fn add_hetzner(f: &mut Launch) {
    f.config["presets"]["hetzner"] = serde_json::json!({
        "env": { "PRESET_SET": "h", "JAIL_PASSED": "preset" },
        "gateway": true,
    });
}

#[test]
fn an_unset_or_empty_preset_is_anthropic() {
    let mut f = Launch::new();
    let argv = |f: &Launch| {
        assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

        let argv = f.run_argv();
        let unit = property(&argv, "--unit").to_owned();

        argv.iter()
            .map(|arg| arg.replace(&unit, "UNIT"))
            .collect::<Vec<_>>()
    };

    add_hetzner(&mut f);

    let unset = argv(&f);

    for value in ["", "anthropic"] {
        f.set("CLAUDE_PRESET", Some(value));
        assert_eq!(argv(&f), unset, "{value:?}");
    }

    assert!(!f.read("systemctl.log").contains("claude-gateway"));
}

#[test]
fn refuses_a_preset_the_config_lacks() {
    let hint = " The hetzner preset exists only when claude.hetzner.keyFile is set.";

    for (value, hetzner, names, hint) in [
        ("bogus", false, "anthropic", hint),
        ("hetzner", false, "anthropic", hint),
        ("bogus", true, "anthropic, hetzner", ""),
    ] {
        let mut f = Launch::new();

        if hetzner {
            add_hetzner(&mut f);
        }

        f.set("CLAUDE_PRESET", Some(value));
        f.assert_refused(&format!(
            "Fatal: CLAUDE_PRESET \"{value}\" is not a preset; choose one of {names} or unset \
             it.{hint}\n"
        ));
        assert!(!f.read("systemctl.log").contains("claude-gateway"));
    }
}

#[test]
fn a_gateway_preset_routes_through_the_gateway_with_its_variables() {
    let mut f = Launch::new();
    let port = serve_gateway(&mut f);

    add_hetzner(&mut f);
    f.set("CLAUDE_PRESET", Some("hetzner"));
    f.set("JAIL_PASSED", Some("shell"));

    let argv = assert_routes_through_the_gateway(&f, port);
    let values = |name: &str| {
        argv.iter()
            .filter_map(|arg| arg.strip_prefix(name)?.strip_prefix('='))
            .collect::<Vec<_>>()
    };

    assert_eq!(values("PRESET_SET"), ["h"]);
    // JAIL_PASSED is in passEnv; systemd-run keeps the last -E, so the preset's value wins.
    assert_eq!(values("JAIL_PASSED"), ["shell", "preset"]);
    assert!(
        !argv.iter().any(|arg| arg.contains("CLAUDE_PRESET")),
        "{argv:?}"
    );
}

#[test]
fn refuses_a_gateway_preset_with_claude_gateway() {
    let mut f = Launch::new();

    add_hetzner(&mut f);
    f.set("CLAUDE_PRESET", Some("hetzner"));
    f.set("CLAUDE_GATEWAY", Some("1"));
    f.assert_refused(PRESET_CLASH);
    assert!(!f.read("systemctl.log").contains("claude-gateway"));
}

#[test]
fn the_configured_default_counts_only_without_claude_gateway() {
    for default in [false, true] {
        for value in [None, Some(""), Some("0"), Some("1")] {
            for name in ["anthropic", "hetzner"] {
                let case = format!("default {default}, {value:?}, {name}");
                let mut f = Launch::new();
                let port = serve_gateway(&mut f);

                eprintln!("{case}");
                add_hetzner(&mut f);
                f.config["gatewayDefault"] = default.into();
                f.set("CLAUDE_GATEWAY", value);
                f.set("CLAUDE_PRESET", Some(name));

                // Only the anthropic preset needs a signed-in account.
                if name == "anthropic" {
                    add_claude_account(&f);
                }

                match (name, value, default) {
                    ("hetzner", Some("1"), _) => f.assert_refused(PRESET_CLASH),
                    ("hetzner", _, _) | (_, Some("1"), _) | (_, None | Some(""), true) => {
                        assert_routes_through_the_gateway(&f, port);
                    }
                    _ => assert_skips_the_gateway(&f, &case),
                }
            }
        }
    }
}

#[test]
fn a_childs_gateway_preset_goes_with_an_inherited_claude_gateway() {
    let mut f = Launch::new();
    let port = serve_gateway(&mut f);

    add_hetzner(&mut f);
    f.cwd = f.repo.clone();
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.set("CLAUDE_BIND_RO", f.task.join("t").to_str());
    f.set("CLAUDE_PRESET", Some("hetzner"));
    f.set("CLAUDE_GATEWAY", Some("1"));
    assert_routes_through_the_gateway(&f, port);
}

#[test]
fn a_gateway_preset_without_the_key_names_the_preset() {
    let mut f = Launch::new();

    add_hetzner(&mut f);
    f.set("CLAUDE_PRESET", Some("hetzner"));
    f.assert_refused(
        "Fatal: no gateway key; run claude-gateway key outside the jail; or unset \
         CLAUDE_PRESET or choose a preset other than hetzner.\n",
    );
}

#[test]
fn refuses_when_the_gateway_does_not_start() {
    let mut f = Launch::new();
    let key = f.home.join(".local/state/claude-gateway/api-key");

    fs::create_dir_all(key.parent().unwrap()).unwrap();
    fs::write(&key, "k").unwrap();
    add_claude_account(&f);
    f.touch("down-start");
    f.set("CLAUDE_GATEWAY", Some("1"));
    f.assert_refused(
        "Fatal: cannot start claude-gateway; check that the home-manager config is switched, \
         or see journalctl --user -u claude-gateway and run systemctl --user reset-failed \
         claude-gateway; or set CLAUDE_GATEWAY=0 to use the org login.\n",
    );
}
