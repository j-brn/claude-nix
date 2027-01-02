//! Launches approved ahead, and the grant and revoke requests.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{self, Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use test_support::{WAIT, bash, install_executable, wait_until};

use crate::attach_terminal::Server;
use crate::fixture::{
    Fixture, Launcher, TASK, add_job, discovery_with_claude_json, job_unit, launch, launch_lines,
    reply, session_unit, set_job_state, trusted, unit,
};

const LIMITS: &str =
    "a grant takes 1 to 1440 minutes and at most 8 launches with a count of 1 to 9";
const REVOKE: &str = r#"{"revoke":{}}"#;
const REVOKED: &str = "cancelled by a revoke";
const EXISTS: &str = "there is an away approval already; revoke it first";
const NOT_APPROVED: &str = "not approved ahead";

fn entry(repo: &str, count: u32) -> Value {
    json!({ "repo": repo, "count": count })
}

fn grant_for(mode: &str, minutes: u32, launches: &[Value]) -> String {
    json!({ "grant": { "mode": mode, "minutes": minutes, "launches": launches } }).to_string()
}

fn grant(mode: &str, launches: &[Value]) -> String {
    grant_for(mode, 720, launches)
}

fn ok(name: &str) -> (i32, String, String) {
    (0, reply(&[name], &[]), String::new())
}

fn refused(refused: &[(&str, &str)]) -> (i32, String, String) {
    (1, reply(&[], refused), String::new())
}

/// `text` with its rows joined to one.
fn joined(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Launcher {
    /// Approves `launches` ahead and returns the number of prompts shown so far.
    fn approve(&self, mode: &str, launches: &[Value]) -> usize {
        assert_eq!(self.task_launch(&grant(mode, launches)), ok("grant"));

        self.fx.zenity.prompts().len()
    }

    /// Ends every session the fake tmux has started.
    fn end_sessions(&self) {
        fs::remove_file(self.file("units")).unwrap();
    }
}

#[test]
fn an_approved_launch_asks_nothing_and_counts() {
    let l = Launcher::start();
    let app = l.repo("app");

    l.add_brief("app", "brief-2.md");
    l.add_brief("app", "brief-3.md");
    l.jail_appears(&app, "app");
    assert_eq!(l.approve("attended", &[entry(&app, 2)]), 1);

    for brief in ["brief-1.md", "brief-2.md"] {
        assert_eq!(l.task_launch(&launch(&[(&app, brief)])), ok(&app));
        l.end_sessions();
    }
    assert_eq!(l.fx.zenity.prompts().len(), 1);
    assert_eq!(
        l.used().as_deref(),
        Some("app/brief-1.md\napp/brief-2.md\n")
    );
    assert!(l.log.logged(&format!("demo granted repos=\"{app}\"")));

    // Used up, so the usual two questions come.
    assert_eq!(l.task_launch(&launch(&[(&app, "brief-3.md")])), ok(&app));
    assert_eq!(l.fx.zenity.prompts().len(), 3);
}

#[test]
fn an_approved_launch_still_meets_every_refusal() {
    let l = Launcher::start();
    let app = l.repo("app");

    l.add_brief("app", "brief-2.md");
    l.jail_appears(&app, "app");
    l.approve("away", &[entry(&app, 2)]);

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-9.md")])),
        refused(&[(&app, "brief not found")])
    );
    fs::write(l.file("units"), unit(&app)).unwrap();
    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        refused(&[(&app, "a jail runs in the repository")])
    );
    l.end_sessions();

    // None of them has used a start.
    assert_eq!(l.task_launch(&launch(&[(&app, "brief-1.md")])), ok(&app));
    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-2.md")])),
        refused(&[(&app, "its session already runs")])
    );
    l.end_sessions();
    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        refused(&[(&app, "brief already used")])
    );

    // A start that fails has used its count, and the brief is spent.
    fs::remove_file(l.file("units.app")).unwrap();
    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-2.md")])),
        refused(&[(&app, "no jail unit appeared")])
    );
    l.add_brief("app", "brief-3.md");
    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-3.md")])),
        refused(&[(&app, NOT_APPROVED)])
    );
    assert_eq!(l.fx.zenity.prompts().len(), 1);
}

#[test]
fn a_partly_covered_request_is_asked_or_refused_as_a_whole() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let both = launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")]);

    l.jail_appears(&app, "app");
    l.jail_appears(&lib, "lib_rs");
    l.approve("attended", &[entry(&app, 1)]);
    l.fx.zenity.set("answer", "1");
    assert_eq!(
        l.task_launch(&both),
        refused(&[(&app, "denied"), (&lib, "denied")])
    );
    assert!(
        l.fx.zenity.prompts()[1].contains("asks to start 2 child sessions"),
        "{:?}",
        l.fx.zenity.prompts()
    );

    l.fx.zenity.set("answer", "0");
    assert_eq!(l.approve("away", &[entry(&app, 1)]), 3);
    assert_eq!(
        l.task_launch(&both),
        refused(&[(&app, NOT_APPROVED), (&lib, NOT_APPROVED)])
    );
    assert_eq!(l.used(), None);

    // The listed one keeps its start.
    assert_eq!(l.task_launch(&launch(&[(&app, "brief-1.md")])), ok(&app));
    assert_eq!(l.fx.zenity.prompts().len(), 3);
}

#[test]
fn another_line_or_preset_is_not_covered() {
    let l = Launcher::start();
    let app = l.repo("app");

    l.add_brief("app+api", "brief-1.md");
    l.add_brief("app+web", "brief-1.md");
    l.jail_appears(&app, "app+api");
    l.approve(
        "away",
        &[json!({ "repo": app, "line": "api", "preset": "hetzner", "count": 1 })],
    );

    let request = |line: Option<&str>, preset: Option<&str>| {
        let mut entry = json!({ "repo": app, "brief": "brief-1.md" });

        for (key, value) in [("line", line), ("preset", preset)] {
            if let Some(value) = value {
                entry[key] = value.into();
            }
        }

        json!({ "launch": [entry] }).to_string()
    };

    for (line, preset) in [
        (None, Some("hetzner")),
        (Some("web"), Some("hetzner")),
        (Some("api"), None),
        (Some("api"), Some("glm")),
    ] {
        let name = line.map_or_else(|| app.clone(), |line| format!("{app}+{line}"));

        assert_eq!(
            l.task_launch(&request(line, preset)),
            refused(&[(&name, NOT_APPROVED)])
        );
    }
    assert_eq!(
        l.task_launch(&request(Some("api"), Some("hetzner"))),
        ok(&format!("{app}+api"))
    );
}

#[test]
fn a_job_or_a_session_of_another_task_takes_the_approval_away() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = launch(&[(&app, "brief-1.md")]);
    let other = l.fx.root.join("other.out/app").display().to_string();
    let job = "1766620800-42";

    add_job(&l.fx.base.join("home"), job, "train", &app, false);
    set_job_state(&l.fx.short, job, "active running 0 0");

    for (mode, reason, prompts) in [("attended", "denied", 1), ("away", NOT_APPROVED, 0)] {
        l.fx.zenity.set("answer", "0");

        let before = l.approve(mode, &[entry(&app, 1)]);

        l.fx.zenity.set("answer", "1");

        for units in [job_unit(job, &app), session_unit(&app, &other)] {
            let shown = l.fx.zenity.prompts().len();

            fs::write(l.file("units"), units).unwrap();
            assert_eq!(l.task_launch(&request), refused(&[(&app, reason)]));
            assert_eq!(l.fx.zenity.prompts().len(), shown + prompts);
        }
        l.end_sessions();
        assert_eq!(l.fx.zenity.prompts().len(), before + 2 * prompts);
    }

    l.jail_appears(&app, "app");
    assert_eq!(l.task_launch(&request), ok(&app));
}

#[test]
fn an_away_approval_refuses_the_rest_until_a_revoke() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = launch(&[(&app, "brief-1.md")]);

    // Nothing to approve raises no prompt.
    assert_eq!(l.approve("away", &[]), 0);
    assert_eq!(l.task_launch(&request), refused(&[(&app, NOT_APPROVED)]));

    for mode in ["attended", "away"] {
        assert_eq!(
            l.task_launch(&grant(mode, &[entry(&app, 1)])),
            refused(&[("", EXISTS)])
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());

    assert_eq!(l.task_launch(REVOKE), ok("revoke"));
    l.jail_appears(&app, "app");
    assert_eq!(l.task_launch(&request), ok(&app));
    assert_eq!(l.fx.zenity.prompts().len(), 2);
}

#[test]
fn a_new_approval_replaces_an_attended_one_only_after_a_yes() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.jail_appears(&app, "app");
    l.jail_appears(&lib, "lib_rs");
    l.approve("attended", &[entry(&app, 1)]);
    l.fx.zenity.set("answer", "1");
    assert_eq!(
        l.task_launch(&grant("away", &[entry(&lib, 1)])),
        refused(&[("", "denied")])
    );
    assert_eq!(l.task_launch(&launch(&[(&app, "brief-1.md")])), ok(&app));

    l.fx.zenity.set("answer", "0");
    l.approve("attended", &[entry(&app, 1)]);
    assert_eq!(l.approve("away", &[entry(&lib, 1)]), 4);
    l.end_sessions();
    l.add_brief("app", "brief-2.md");
    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-2.md")])),
        refused(&[(&app, NOT_APPROVED)])
    );
    assert_eq!(l.task_launch(&launch(&[(&lib, "brief-1.md")])), ok(&lib));
    assert_eq!(l.fx.zenity.prompts().len(), 4);
}

#[test]
fn a_revoke_ends_the_approval_and_cancels_an_open_prompt() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = launch(&[(&app, "brief-1.md")]);

    l.approve("attended", &[entry(&app, 2)]);
    assert_eq!(l.task_launch(REVOKE), ok("revoke"));
    assert!(l.log.logged("demo revoked left=2"));

    l.fx.zenity.hold_prompt();

    // The yes to each of them comes after the revoke.
    for (open, name) in [
        (&grant("attended", &[entry(&app, 1)]), ""),
        (&request, app.as_str()),
    ] {
        let _ = fs::remove_file(l.fx.base.join("entered"));
        let _ = fs::remove_file(l.fx.base.join("release"));

        thread::scope(|s| {
            let first = s.spawn(|| l.task_launch(open));

            assert!(l.fx.zenity.entered());
            assert_eq!(l.task_launch(REVOKE), ok("revoke"));
            l.fx.zenity.set("release", "");
            assert_eq!(first.join().unwrap(), refused(&[(name, REVOKED)]));
        });
    }
    // The checklist was open, and no second question followed it.
    assert_eq!(l.fx.zenity.prompts().len(), 3);
    assert_eq!(l.used(), None);

    l.jail_appears(&app, "app");
    assert_eq!(l.task_launch(&request), ok(&app));
    assert_eq!(l.fx.zenity.prompts().len(), 5);
}

#[test]
fn a_revoke_during_the_second_question_starts_nothing() {
    let l = Launcher::start();
    let app = l.repo("app");
    let base = l.fx.base.display();

    l.fx.zenity.set(
        "hook",
        &format!(
            "if [[ ! $checklist ]]; then touch '{base}/entered'; \
             while [[ ! -e '{base}/release' ]]; do sleep 0.05; done; fi\n"
        ),
    );

    thread::scope(|s| {
        let first = s.spawn(|| l.task_launch(&launch(&[(&app, "brief-1.md")])));

        assert!(l.fx.zenity.entered());
        assert_eq!(l.task_launch(REVOKE), ok("revoke"));
        l.fx.zenity.set("release", "");
        assert_eq!(first.join().unwrap(), refused(&[(&app, REVOKED)]));
    });
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);
}

#[test]
fn a_grant_outside_the_limits_is_refused_without_a_prompt() {
    let l = Launcher::start();
    let (app, spare, stray) = (l.repo("app"), l.repo("spare"), l.fx.repo("outside/stray"));
    let lines = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| json!({ "repo": app, "line": format!("l{i}"), "count": 9 }))
            .collect()
    };

    for request in [
        grant_for("away", 0, &[]),
        grant_for("away", 1441, &[entry(&app, 1)]),
        grant("away", &[entry(&app, 0)]),
        grant("away", &[entry(&app, 10)]),
        grant("away", &lines(9)),
    ] {
        assert_eq!(
            l.task_launch(&request),
            refused(&[("", LIMITS)]),
            "{request}"
        );
    }

    for (entries, reasons) in [
        (
            vec![entry(&app, 1), entry(&app, 2)],
            vec![
                (app.clone(), "another repository was refused"),
                (app.clone(), "named twice"),
            ],
        ),
        (
            vec![entry(&spare, 1)],
            vec![(spare.clone(), "not in the task")],
        ),
        (
            vec![entry(&stray, 1)],
            vec![(stray.clone(), "not in the task")],
        ),
        (
            vec![json!({ "repo": app, "line": "API", "count": 1 })],
            vec![(format!("{app}+API"), "invalid line")],
        ),
        (
            vec![json!({ "repo": app, "preset": "a b", "count": 1 })],
            vec![(app.clone(), "invalid preset")],
        ),
    ] {
        let reasons: Vec<(&str, &str)> = reasons
            .iter()
            .map(|(name, reason)| (name.as_str(), *reason))
            .collect();

        assert_eq!(l.task_launch(&grant("away", &entries)), refused(&reasons));
    }

    for request in [
        json!({ "grant": { "minutes": 1, "launches": [] } }),
        json!({ "grant": { "mode": "away", "minutes": 1, "launches": [], "reason": "x" } }),
    ] {
        assert_eq!(
            l.task_launch(&request.to_string()),
            refused(&[("", "malformed request")])
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());

    assert_eq!(
        l.task_launch(&grant_for("away", 1440, &[entry(&app, 9)])),
        ok("grant")
    );
}

#[test]
fn a_list_too_long_for_a_dialog_approves_nothing() {
    let l = Launcher::start();
    let app = l.repo("app");
    let launches: Vec<Value> = (0..8)
        .map(|i| {
            json!({
                "repo": app, "line": format!("line{i}"), "preset": "p".repeat(32), "count": 1,
            })
        })
        .collect();

    assert_eq!(
        l.task_launch(&grant("away", &launches)),
        refused(&[(
            "",
            "undecided, no terminal could answer the prompt in time, or none could show it and no \
             dialog could show it whole"
        )])
    );
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn the_prompt_lists_each_entry_and_what_the_children_may_do() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.approve(
        "attended",
        &[
            entry(&app, 3),
            json!({ "repo": lib, "line": "api", "preset": "hetzner", "count": 1 }),
        ],
    );

    let attended = l.fx.zenity.prompts().remove(0);
    let flat = joined(&attended);

    for part in [
        "Meta orchestrator \"demo\" asks to start these child sessions without asking again, for \
         12 h 0 min after you approve:",
        &format!("3 x {app} (preset anthropic)"),
        &format!("1 x {lib}+api (preset hetzner)"),
        "The briefs are not shown here.",
        "Each runs unattended in auto mode with no host-run. Unless the SSH agent is off, your key \
         signs commits unasked. A push or login that is not approved ahead asks, or is refused \
         under /away.",
        "Sessions of one repository share its checkout and git data",
        &format!(
            "Each child can read every other repository of the task, untracked files included: {app} {lib}"
        ),
        "Look at one with claude-attach demo <slug>.",
        "Everything else still asks,",
    ] {
        assert!(flat.contains(part), "{part}\n{attended}");
    }
    assert!(!flat.contains("new to the task"), "{attended}");
    assert_eq!(
        l.fx.zenity.args()[..6],
        [
            "--question",
            "--no-markup",
            "--default-cancel",
            "--timeout=45",
            "--title=Claude meta orchestrator",
            "--width=760",
        ]
    );

    l.approve("away", &[entry(&app, 1)]);

    let away = joined(&l.fx.zenity.prompts()[1]);

    for part in [
        "A push or login that is not approved ahead asks, or is refused under /away.",
        "Everything else is refused until /back,",
    ] {
        assert!(away.contains(part), "{part}\n{away}");
    }
}

#[test]
fn an_approved_launch_makes_a_new_repository_a_member() {
    let l = discovery_with_claude_json();
    let app = l.repo("app");

    l.add_brief("app+api", "brief-1.md");
    l.jail_appears(&app, "app");
    l.jail_appears(&app, "app+api");
    l.approve(
        "away",
        &[
            entry(&app, 1),
            json!({ "repo": app, "line": "api", "count": 1 }),
        ],
    );

    let prompt = l.fx.zenity.prompts().remove(0);
    let flat = joined(&prompt);

    assert!(
        flat.contains(&format!("1 x {app} (preset anthropic) new"))
            && flat.contains(&format!("1 x {app}+api (preset anthropic) new"))
            && flat.contains("1 of 1 repositories are new to the task."),
        "{prompt}"
    );
    assert_eq!(l.members(), None);
    assert!(!trusted(&l, &app));

    assert_eq!(
        l.task_launch(&launch_lines(&[
            (&app, "brief-1.md", None),
            (&app, "brief-1.md", Some("api"))
        ])),
        (0, reply(&[&app, &format!("{app}+api")], &[]), String::new())
    );
    assert_eq!(l.members(), Some(format!("{app}\n")));
    assert!(trusted(&l, &app));
    assert_eq!(l.fx.zenity.prompts().len(), 1);
}

#[test]
fn an_approved_launch_is_refused_beside_what_started_after_the_match() {
    let job = "1766620800-42";

    for (is_job, reason) in [
        (true, "a job started in the repository"),
        (false, "a session of another task started in the repository"),
    ] {
        let l = Launcher::start();
        let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
        let other = l.fx.root.join("other.out/app").display().to_string();

        l.approve("away", &[entry(&app, 1), entry(&lib, 1)]);
        set_job_state(&l.fx.short, job, "active running 0 0");
        // The first look at the units is the one before the match.
        fs::write(
            l.file("units.next"),
            if is_job {
                job_unit(job, &app)
            } else {
                session_unit(&app, &other)
            },
        )
        .unwrap();

        assert_eq!(
            l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
            refused(&[(&app, reason), (&lib, "another repository was refused")])
        );
        assert!(l.tmux_calls().is_empty());
        assert_eq!(l.used(), None);
        assert_eq!(l.fx.zenity.prompts().len(), 1);
    }
}

#[test]
fn a_prompted_launch_still_starts_beside_a_session_that_came_during_the_prompt() {
    let l = Launcher::start();
    let app = l.repo("app");
    let other = l.fx.root.join("other.out/app").display().to_string();

    l.jail_appears(&app, "app");
    fs::write(l.file("units.next"), session_unit(&app, &other)).unwrap();
    assert_eq!(l.task_launch(&launch(&[(&app, "brief-1.md")])), ok(&app));
}

#[test]
fn an_approved_launch_whose_member_record_fails_starts_nothing() {
    let l = discovery_with_claude_json();
    let app = l.repo("app");
    let state = l.fx.root.join(format!("{TASK}.state/repos"));
    let request = launch(&[(&app, "brief-1.md")]);

    l.approve("away", &[entry(&app, 1)]);
    fs::create_dir(&state).unwrap();
    assert_eq!(
        l.task_launch(&request),
        refused(&[(&app, "could not record the members")])
    );
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);
    assert!(!trusted(&l, &app));

    // Its count is spent all the same.
    fs::remove_dir(&state).unwrap();
    assert_eq!(l.task_launch(&request), refused(&[(&app, NOT_APPROVED)]));
}

/// A client of a real tmux server whose one pane stands for Claude.
struct Client {
    server: Server,
    socket: PathBuf,
    script: Child,
}

impl Client {
    fn attach(socket: PathBuf) -> Self {
        let attach = format!(
            "stty cols 120 rows 50; exec tmux -u -S '{}' attach",
            socket.display()
        );
        let server = Server::start(socket.clone(), &["--", "sleep", "1000"]);
        let script = Command::new("script")
            .args(["-qfec", &attach, "/dev/null"])
            .env("TERM", "xterm-256color")
            .env("SHELL", bash())
            .env_remove("TMUX")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let client = Self {
            server,
            socket,
            script,
        };

        assert!(wait_until(|| client.session() == "$0", WAIT));

        client
    }

    /// The session the client is on.
    fn session(&self) -> String {
        self.server
            .tmux(&["list-clients", "-F", "#{session_id}"])
            .trim()
            .into()
    }

    /// Whether the client gets to a prompt that shows `text` within `seconds`.
    fn shows(&self, text: &str, seconds: u64) -> bool {
        wait_until(
            || {
                let session = self.session();

                // Fails for a prompt that closed since, as its session is gone with it.
                let captured = Command::new("tmux")
                    .arg("-S")
                    .arg(&self.socket)
                    .args(["capture-pane", "-p", "-t", &format!("{session}:")])
                    .env_remove("TMUX")
                    .output()
                    .unwrap();

                session != "$0"
                    && captured.status.success()
                    && String::from_utf8_lossy(&captured.stdout).contains(text)
            },
            seconds,
        )
    }

    fn press(&mut self, keys: &[u8]) {
        self.script.stdin.as_mut().unwrap().write_all(keys).unwrap();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // A script that has already ended needs no kill.
        let _ = self.script.kill();
        let _ = self.script.wait();
    }
}

#[test]
fn a_revoke_alone_closes_an_open_prompt_in_tmux() {
    let fx = Fixture::new();
    let app = fx.repo("projects/app");
    let mut client = Client::attach(fx.short.join("meta.sock"));
    let mut command = fx.command(process::id(), TASK, std::slice::from_ref(&app));
    let variable = client.server.tmux(&[
        "display-message",
        "-p",
        "-t",
        "%0",
        "#{socket_path},#{pid},0",
    ]);

    install_executable(
        &fx.base.join("tmux"),
        &format!("#!{}\nexec tmux \"$@\"\n", bash().display()),
    );
    command
        .env("XDG_RUNTIME_DIR", &fx.short)
        .env("TMUX", variable.trim_end())
        .env("TMUX_PANE", "%0")
        .env("CLAUDE_JAIL_TMUX", "1");

    let l = Launcher::run(fx, command, TASK);
    let launch = launch(&[(&app, "brief-1.md")]);
    let grant = grant("attended", &[entry(&app, 1)]);

    for (request, name, question) in [
        (&grant, "", "Allow"),
        (&launch, app.as_str(), "Continue"),
        (&launch, app.as_str(), "Allow"),
    ] {
        thread::scope(|s| {
            let asked = s.spawn(|| l.task_launch(request));

            if request == &launch && question == "Allow" {
                assert!(client.shows("Continue", WAIT));

                // A prompt takes a key only after a quiet second, and the second one starts on No.
                assert!(wait_until(
                    || {
                        if client.shows("Continue", 0) {
                            client.press(b"\r");
                        }

                        client.shows(question, 5)
                    },
                    WAIT
                ));
            } else {
                assert!(client.shows(question, WAIT));
            }

            let start = Instant::now();

            assert_eq!(l.task_launch(REVOKE), ok("revoke"));
            assert_eq!(asked.join().unwrap(), refused(&[(name, REVOKED)]));
            // Left alone, each question stays for the 45 seconds of the prompt timeout.
            assert!(start.elapsed() < Duration::from_secs(40), "{question}");
        });
        assert!(wait_until(|| client.session() == "$0", WAIT));
    }
    assert!(l.fx.zenity.prompts().is_empty());
    assert_eq!(l.used(), None);
}
