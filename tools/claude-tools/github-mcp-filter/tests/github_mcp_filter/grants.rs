use std::process::Output;
use std::thread;

use serde_json::{Value, json};
use test_support::{WAIT, wait_until};

use crate::fixture::{Fixture, UNIT, said};
use crate::writes::{
    COMMIT, DENIED, DISPATCH, GitHub, HEAD, NEW, PROMPT_OPEN, PULL, dispatch, merge, of_run, pull,
    with,
};

const MERGE_ENTRY: &str = "merge o/r#5 squash";
const RUN_ENTRY: &str = r#"run-workflow o/r ci.yml release/1.x {"env": "prod", "dry": "false"}"#;
const NOT_GRANTED: &str =
    "not in the away grant, or what it is about has changed since; /back ends it";

/// The exit code, what was printed and the error.
fn printed(output: &Output) -> (i32, &str, &str) {
    (
        output.status.code().unwrap(),
        str::from_utf8(&output.stdout).unwrap(),
        str::from_utf8(&output.stderr).unwrap(),
    )
}

impl Fixture {
    fn grant(&self, mode: &str, entries: &[&str]) {
        let output = self.client(&[&["grant", mode, "90"], entries].concat());

        assert_eq!(printed(&output), (0, "granted for 90 minutes\n", ""));
    }

    /// The same where a dialog has no room for all entries; returns the text of the prompt.
    fn grant_in_terminal(&self, mode: &str, entries: &[&str]) -> String {
        let fields = thread::scope(|scope| {
            let granted = scope.spawn(|| self.grant(mode, entries));
            let fields = self.tmux.answer("allow");

            granted.join().unwrap();
            fields
        });

        fields
            .into_iter()
            .find(|field| field.contains("without asking again"))
            .unwrap()
    }

    fn grant_refused(&self, words: &[&str], reason: &str) {
        let output = self.client(words);
        let (code, out, err) = printed(&output);

        assert_eq!((code, out), (125, ""), "{words:?}");
        assert!(
            err.starts_with("claude-github: ") && err.contains(reason),
            "{words:?}: {err}"
        );
    }

    fn revoke(&self) {
        let output = self.client(&["revoke"]);

        assert_eq!(printed(&output), (0, "revoked\n", ""));
    }
}

#[test]
fn a_grant_shows_the_facts_of_each_entry() {
    let merge = format!(
        "merge a pull request\n\
         Repository:\n» o/r\n\
         Pull request:\n» 5\n\
         Title:\n» \"Add the \\\"x\\\" option\"\n\
         Author:\n» \"mona\"\n\
         Branch:\n» \"feature\"\n\
         Goes into:\n» main\n\
         Head commit:\n» {HEAD}\n\
         Method:\n» squash\n\
         GitHub writes the commit message."
    );
    let sentence = format!(
        "Claude jail {UNIT} asks to send these requests to GitHub\n\
         without asking again, for 1 h 30 min after you approve:"
    );

    assert_eq!(
        GitHub::new()
            .in_terminal()
            .grant_in_terminal("attended", &[MERGE_ENTRY, RUN_ENTRY]),
        format!(
            "{sentence}\n\n\
                 Request 1 of 2, once: {merge}\n\n\
                 Request 2 of 2, once: run a workflow\n\
                 Repository:\n» o/r\n\
                 Workflow:\n» ci.yml\n\
                 Branch or tag:\n» release/1.x\n\
                 Its commit now:\n» {HEAD}\n\
                 Input 1 of 2:\n» \"dry\": \"false\"\n\
                 Input 2 of 2:\n» \"env\": \"prod\"\n\n\
                 This runs the code of that ref with the repository's secrets. The ref\n\
                 can change until GitHub starts the run.\n\n\
                 Everything else still asks."
        )
    );

    let fixture = GitHub::new().fixture();

    fixture.grant("away", &[MERGE_ENTRY]);
    assert_eq!(
        fixture.zenity.prompts(),
        [format!(
            "{sentence}\n\n\
                 Request 1 of 1, once: {merge}\n\n\
                 Everything else is refused until /back."
        )]
    );
    assert!(
        fixture
            .zenity
            .args()
            .contains(&"--title=Claude approval ahead".into())
    );
}

#[test]
fn what_matches_runs_once_and_the_mode_decides_about_the_rest() {
    for mode in ["attended", "away"] {
        let fixture = GitHub::new().in_terminal();
        let mut prompts = 1;
        // Whether a call that is not granted reaches the user, which only happens while they are
        // there.
        let mut asks = |tool: &str, arguments: &Value| {
            if mode == "away" {
                let said = fixture.ask(tool, arguments);

                assert_eq!(said, NOT_GRANTED, "{tool} {arguments}");
            } else {
                let said = fixture.ask_in_terminal(tool, arguments, "deny");

                prompts += 1;
                assert_eq!(said, DENIED);
            }

            assert_eq!(fixture.tmux.showings(), prompts);
        };

        fixture.grant_in_terminal(mode, &[MERGE_ENTRY, RUN_ENTRY]);

        for (key, value) in [
            ("merge_method", json!("merge")),
            ("commit_title", json!("t")),
            ("commit_message", json!("")),
        ] {
            asks("merge_pull_request", &with(merge(), key, value));
        }

        for inputs in [
            json!({}),
            json!({"env": "prod"}),
            json!({"env": "prod", "dry": "x"}),
        ] {
            asks("run_workflow", &with(dispatch(), "inputs", inputs));
        }

        asks("rerun_workflow_run", &of_run());
        assert_eq!(fixture.writes(), []);

        assert_eq!(
            fixture.ask("merge_pull_request", &merge()),
            format!("merged as {NEW}")
        );
        assert_eq!(
            fixture.ask("run_workflow", &dispatch()),
            "started, workflow_run_id 99"
        );
        assert_eq!(fixture.writes().len(), 2);

        asks("merge_pull_request", &merge());
        asks("run_workflow", &dispatch());
        assert_eq!(fixture.writes().len(), 2);
        assert!(fixture.log.logged(&format!(
            "{UNIT} granted left=1 merge o/r#5 squash head={HEAD} base=main"
        )));

        fixture.revoke();
        assert_eq!(
            fixture.ask_in_terminal("run_workflow", &dispatch(), "allow"),
            "started, workflow_run_id 99"
        );
    }
}

#[test]
fn a_merge_that_changed_since_the_approval_is_not_covered() {
    let github = GitHub::new();
    let fixture = github.fixture();

    fixture.grant("away", &[MERGE_ENTRY]);

    for now in [pull(NEW, "main"), pull(HEAD, "dev")] {
        github.set(PULL, Some((200, now)));
        assert_eq!(fixture.ask("merge_pull_request", &merge()), NOT_GRANTED);
    }

    github.set(PULL, Some((200, pull(HEAD, "main"))));
    assert_eq!(
        fixture.ask("merge_pull_request", &merge()),
        format!("merged as {NEW}")
    );
}

#[test]
fn the_same_workflow_twice_is_two_uses() {
    let fixture = GitHub::new().in_terminal();
    let run = || fixture.ask("run_workflow", &dispatch());

    fixture.grant_in_terminal("away", &[RUN_ENTRY, RUN_ENTRY]);
    assert_eq!(run(), "started, workflow_run_id 99");
    assert_eq!(run(), "started, workflow_run_id 99");
    assert_eq!(run(), NOT_GRANTED);
    assert_eq!(fixture.tmux.showings(), 1);
}

#[test]
fn a_use_is_not_given_back_after_a_failure() {
    let github = GitHub::new();
    let fixture = github.fixture();

    fixture.grant("away", &[RUN_ENTRY]);
    github.set(DISPATCH, None);
    assert!(
        fixture
            .ask("run_workflow", &dispatch())
            .starts_with("outcome unknown")
    );
    assert_eq!(fixture.ask("run_workflow", &dispatch()), NOT_GRANTED);
    assert_eq!(fixture.writes().len(), 1);
}

#[test]
fn away_without_entries_needs_no_yes_and_refuses_all_writes() {
    let fixture = GitHub::new().fixture();

    fixture.grant("away", &[]);
    assert_eq!(fixture.ask("merge_pull_request", &merge()), NOT_GRANTED);
    fixture.grant_refused(&["grant", "away", "60"], "there is an away grant already");
    fixture.grant_refused(
        &["grant", "attended", "60", MERGE_ENTRY],
        "there is an away grant already",
    );
    assert_eq!(fixture.zenity.prompts(), [""; 0]);
}

#[test]
fn other_grants_are_refused_without_a_prompt() {
    let github = GitHub::new();
    let fixture = github.fixture();
    let forms = "an entry is `merge OWNER/REPO#N METHOD`";

    for (words, reason) in [
        (&["grant"][..], "usage: "),
        (&["revoke", "x"], "usage: "),
        (&["grant", "away", "x"], "usage: "),
        (&["grant", "away", "-1"], "usage: "),
        (&["grant", "gone", "60"], "malformed request"),
        (&["grant", "attended", "60"], "needs an entry"),
        (&["grant", "away", "0"], "1 to 1440 minutes"),
        (&["grant", "away", "1441"], "1 to 1440 minutes"),
        (
            &[&["grant", "away", "60"], &[RUN_ENTRY; 9][..]].concat(),
            "at most 8 entries",
        ),
        (
            &["grant", "away", "60", MERGE_ENTRY, "merge O/R#5 squash"],
            "entry 2: this merge is in the list already",
        ),
        (&["grant", "away", "60", "rerun o/r 7"], forms),
        (&["grant", "away", "60", ""], forms),
        (&["grant", "away", "60", "merge o/r squash"], forms),
        (&["grant", "away", "60", "merge o/r#0 squash"], forms),
        (&["grant", "away", "60", "merge o/r#5 squash now"], forms),
        (&["grant", "away", "60", "merge o/r#5"], forms),
        (&["grant", "away", "60", "merge o/r#5 fast"], "merge method"),
        (
            &["grant", "away", "60", "merge o/../r#5 squash"],
            "OWNER/REPO",
        ),
        (&["grant", "away", "60", "run-workflow o/r ci.yml"], forms),
        (
            &["grant", "away", "60", "run-workflow o/r ci.yml a/status"],
            "ends with /status",
        ),
        (
            &[
                "grant",
                "away",
                "60",
                "run-workflow o/r ci.yml main {\"a\":1}",
            ],
            "no JSON object of strings",
        ),
        (
            &[
                "grant",
                "away",
                "60",
                "run-workflow o/r ci.yml main {\"a\":\"1\",\"a\":\"2\"}",
            ],
            "duplicate key",
        ),
    ] {
        fixture.grant_refused(words, reason);
    }

    github.set(COMMIT, Some((404, json!({"message": "Not Found"}))));
    fixture.grant_refused(
        &["grant", "away", "60", MERGE_ENTRY, RUN_ENTRY],
        "entry 2: the facts cannot be read, so nothing was sent: GitHub answered 404",
    );
    assert_eq!(fixture.zenity.prompts(), [""; 0]);

    fixture.zenity.set("answer", "1");
    fixture.grant_refused(&["grant", "away", "60", MERGE_ENTRY], "denied");
    fixture.zenity.set("answer", "0");
    assert_eq!(
        fixture.ask("merge_pull_request", &merge()),
        format!("merged as {NEW}")
    );
    assert_eq!(fixture.zenity.prompts().len(), 2);
}

#[test]
fn a_grant_too_large_for_the_filter_is_refused() {
    let fixture = GitHub::new().fixture();
    let commas = ",".repeat(10_000);
    let listing = format!(r#"run-workflow o/r ci.yml main {{"a": "{commas}"}}"#);
    // Six bytes each in the request.
    let escaped = "\u{1}".repeat(100_000);

    for (entries, reason) in [
        ([listing.as_str(), RUN_ENTRY], "at most 10000 values"),
        ([&escaped, &escaped], "at most 1 MiB"),
    ] {
        fixture.grant_refused(&[&["grant", "away", "60"], &entries[..]].concat(), reason);
    }
}

#[test]
fn a_revoke_during_the_prompt_cancels_the_grant() {
    let fixture = GitHub::new().fixture();

    fixture.zenity.hold_prompt();
    thread::scope(|scope| {
        let granted = scope.spawn(|| {
            fixture.grant_refused(
                &["grant", "away", "60", MERGE_ENTRY],
                "not granted, a revoke or another grant came first",
            );
        });

        assert!(fixture.zenity.entered());
        fixture.revoke();
        fixture.zenity.set("release", "");
        granted.join().unwrap();
    });

    fixture.ask("merge_pull_request", &merge());
    assert_eq!(fixture.zenity.prompts().len(), 2);
}

#[test]
fn an_approved_write_needs_no_prompt_while_one_is_open() {
    let fixture = GitHub::new().fixture();
    let mut session = fixture.session();

    fixture.grant("attended", &[MERGE_ENTRY]);
    fixture.zenity.hold_prompt();
    session.call(1, "run_workflow", &dispatch());
    assert!(fixture.zenity.entered());
    fixture.grant_refused(&["grant", "away", "60", RUN_ENTRY], PROMPT_OPEN);
    assert_eq!(
        fixture.ask("merge_pull_request", &merge()),
        format!("merged as {NEW}")
    );
    assert_eq!(fixture.ask("merge_pull_request", &merge()), PROMPT_OPEN);
    fixture.zenity.set("release", "");
    assert_eq!(said(&session.receive()), "started, workflow_run_id 99");
}

#[test]
fn away_without_entries_leaves_an_open_prompt_to_the_user() {
    for (answer, outcome) in [("0", format!("merged as {NEW}")), ("1", DENIED.into())] {
        let fixture = GitHub::new().fixture();
        let mut session = fixture.session();

        fixture.zenity.set("answer", answer);
        fixture.zenity.hold_prompt();
        session.call(1, "merge_pull_request", &merge());
        assert!(fixture.zenity.entered());
        fixture.grant("away", &[]);
        fixture.zenity.set("release", "");
        assert_eq!(said(&session.receive()), outcome);
        assert_eq!(fixture.ask("merge_pull_request", &merge()), NOT_GRANTED);
        assert_eq!(fixture.zenity.prompts().len(), 1);
    }
}

#[test]
fn a_connection_carries_one_request_about_approvals_and_only_as_its_first_line() {
    let fixture = GitHub::new().fixture();
    let revoke = json!({"grant": "revoke"});
    let mut first = fixture.session();

    first.send(&revoke);
    assert_eq!(first.receive(), json!({"ok": "revoked"}));
    assert_eq!(first.next(), None);

    let mut later = fixture.session();

    assert!(later.is_quiet());
    later.send(&revoke);
    assert_eq!(later.receive()["error"]["code"], -32600);

    for request in [
        json!({"grant": "revoke", "x": 1}),
        json!({"grant": "request", "mode": "away", "minutes": 1}),
        json!({"grant": "request", "mode": "away", "minutes": 1, "entries": [], "x": 1}),
        json!({"grant": null}),
    ] {
        let mut session = fixture.session();

        session.send(&request);

        let reply = session.receive();

        assert!(
            reply["error"]
                .as_str()
                .unwrap()
                .starts_with("malformed request"),
            "{request}: {reply}"
        );
    }
}

#[test]
fn a_client_that_leaves_during_the_prompt_gets_no_grant() {
    let fixture = GitHub::new().in_terminal();
    let mut client = fixture.session();

    client.send(&json!({
        "grant": "request", "mode": "away", "minutes": 60, "entries": [MERGE_ENTRY],
    }));

    let (_prompt, question) = fixture.tmux.question();

    assert!(
        question.iter().any(|field| field.ends_with("until /back.")),
        "{question:?}"
    );
    drop(client);
    assert!(wait_until(
        || {
            let lines = fixture.log.lines();

            lines.iter().any(|line| line.contains(" gone grant "))
        },
        WAIT
    ));

    let mut session = fixture.session();

    session.call(1, "merge_pull_request", &merge());
    fixture.tmux.answer("allow");
    assert_eq!(said(&session.receive()), format!("merged as {NEW}"));
}

#[test]
fn a_repository_is_matched_as_github_names_it() {
    let github = GitHub::new();
    let fixture = github.fixture();

    github.set("/repos/O/R/pulls/5", Some((200, pull(HEAD, "main"))));
    fixture.grant("away", &["merge O/R#5 squash"]);
    assert_eq!(
        fixture.ask("merge_pull_request", &merge()),
        format!("merged as {NEW}")
    );
}
