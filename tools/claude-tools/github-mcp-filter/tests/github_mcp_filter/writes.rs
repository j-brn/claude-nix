use std::collections::HashMap;
use std::fs;
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use test_support::{WAIT, wait_until};

use crate::fixture::{Answer, Fixture, UNIT, said};

pub(crate) const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
pub(crate) const NEW: &str = "89abcdef0123456789abcdef0123456789abcdef";
pub(crate) const PULL: &str = "/repos/o/r/pulls/5";
pub(crate) const MERGE: &str = "PUT /repos/o/r/pulls/5/merge";
pub(crate) const COMMIT: &str = "/repos/o/r/commits/release/1.x";
pub(crate) const DISPATCH: &str = "POST /repos/o/r/actions/workflows/ci.yml/dispatches";
const RUN: &str = "/repos/o/r/actions/runs/7";
pub(crate) const DENIED: &str = "denied or not answered in time";
pub(crate) const PROMPT_OPEN: &str = "refused, another host prompt is open";
/// Milliseconds of a second, so that a request may take 1.2 s.
const FAST: u64 = 20;

pub(crate) fn pull(head: &str, base: &str) -> Value {
    json!({
        "state": "open",
        "merged": false,
        "title": "Add the \"x\" option",
        "user": {"login": "mona"},
        "head": {"ref": "feature", "sha": head, "repo": {"full_name": "O/R"}},
        "base": {"ref": base},
    })
}

fn run(status: &str) -> Value {
    json!({
        "name": "CI",
        "event": "push",
        "status": status,
        "head_branch": "main",
        "head_repository": {"full_name": "O/R"},
        "head_sha": HEAD,
    })
}

/// What GitHub answers, which a test can change meanwhile.
#[derive(Clone)]
pub(crate) struct GitHub(Arc<Mutex<HashMap<String, Answer>>>);

impl GitHub {
    /// Every fact is there, and every write succeeds.
    pub(crate) fn new() -> Self {
        let github = Self(Arc::default());

        for (target, status, body) in [
            (PULL, 200, pull(HEAD, "main")),
            (COMMIT, 200, json!({"sha": HEAD})),
            (RUN, 200, run("completed")),
            (MERGE, 200, json!({"merged": true, "sha": NEW})),
            (DISPATCH, 200, json!({"workflow_run_id": 99})),
            (&format!("POST {RUN}/rerun"), 201, json!({})),
            (&format!("POST {RUN}/rerun-failed-jobs"), 201, json!({})),
            (&format!("POST {RUN}/cancel"), 202, Value::Null),
        ] {
            github.set(target, Some((status, body)));
        }

        github
    }

    pub(crate) fn set(&self, target: &str, answer: Answer) {
        self.0.lock().unwrap().insert(target.into(), answer);
    }

    fn answer(&self, target: &str) -> Answer {
        let answers = self.0.lock().unwrap();

        answers
            .get(target)
            .cloned()
            .unwrap_or(Some((404, json!({"message": "Not Found"}))))
    }

    pub(crate) fn fixture(&self) -> Fixture {
        self.spawn(&[])
    }

    pub(crate) fn spawn(&self, options: &[&str]) -> Fixture {
        let github = self.clone();

        Fixture::spawn(
            FAST,
            move |target, _| github.answer(target),
            |_, command| {
                command.args(options);
            },
        )
    }

    /// A filter that shows its prompts in the fake tmux.
    pub(crate) fn in_terminal(&self) -> Fixture {
        let github = self.clone();

        Fixture::spawn(
            FAST,
            move |target, _| github.answer(target),
            |base, command| {
                command
                    .arg("--tmux")
                    .arg(base.join("tmux"))
                    .env("CLAUDE_JAIL_TMUX", "1")
                    .env("TMUX", "/tmux/test,1,0")
                    .env("TMUX_PANE", "%1");
            },
        )
    }
}

pub(crate) fn merge() -> Value {
    json!({"owner": "o", "repo": "r", "pull_number": 5, "merge_method": "squash"})
}

pub(crate) fn dispatch() -> Value {
    json!({
        "owner": "o", "repo": "r", "workflow": "ci.yml", "ref": "release/1.x",
        "inputs": {"env": "prod", "dry": "false"},
    })
}

pub(crate) fn of_run() -> Value {
    json!({"owner": "o", "repo": "r", "run_id": 7})
}

pub(crate) fn with(mut arguments: Value, key: &str, value: impl Into<Value>) -> Value {
    arguments[key] = value.into();
    arguments
}

fn cancel(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}})
}

#[test]
fn a_merge_sends_what_the_prompt_shows() {
    let fixture = GitHub::new().fixture();

    assert_eq!(
        fixture.ask("merge_pull_request", &merge()),
        format!("merged as {NEW}")
    );
    assert_eq!(fixture.requests(), [PULL, PULL, MERGE]);
    assert_eq!(
        fixture.writes(),
        [(
            MERGE.into(),
            format!(r#"{{"merge_method":"squash","sha":"{HEAD}"}}"#)
        )]
    );
    assert_eq!(
        fixture.zenity.prompts(),
        [format!(
            "Claude jail {UNIT} asks to merge a pull request on GitHub:\n\n\
             Repository:\n» o/r\n\
             Pull request:\n» 5\n\
             Title:\n» \"Add the \\\"x\\\" option\"\n\
             Author:\n» \"mona\"\n\
             Branch:\n» \"feature\"\n\
             Goes into:\n» main\n\
             Head commit:\n» {HEAD}\n\
             Method:\n» squash\n\
             GitHub writes the commit message."
        )]
    );

    let args = fixture.zenity.args();

    for option in [
        "--title=Claude GitHub request",
        "--width=760",
        "--no-wrap",
        "--timeout=540",
    ] {
        assert!(args.iter().any(|arg| arg == option), "{option}: {args:?}");
    }

    for line in ["asked ", "allowed ", "sent "] {
        let start = format!("{UNIT} {line}merge o/r#5 squash head={HEAD} base=main");

        assert!(
            fixture.logged_start(&start),
            "{line}: {:?}",
            fixture.log.lines()
        );
    }
}

#[test]
fn the_commit_message_is_shown_whole_and_sent_as_it_is() {
    let fixture = GitHub::new().fixture();
    let arguments = with(
        with(merge(), "commit_title", "Title »"),
        "commit_message",
        "Körper\n\nend",
    );

    fixture.ask("merge_pull_request", &arguments);

    let body: Value = serde_json::from_str(&fixture.writes()[0].1).unwrap();

    assert_eq!(
        body,
        json!({
            "sha": HEAD, "merge_method": "squash",
            "commit_title": "Title »", "commit_message": "Körper\n\nend",
        })
    );
    assert!(fixture.zenity.prompts()[0].ends_with(
        "Commit title:\n» \"Title \\u00bb\"\n\
         Commit message:\n» \"K\\u00f6rper\\n\\nend\""
    ));
    assert!(fixture.logged_start(&format!("{UNIT} sent merge ")));
    assert!(
        fixture
            .log
            .lines()
            .iter()
            .all(|line| !line.contains("Title") && !line.contains("rper"))
    );
}

#[test]
fn the_workflow_writes_send_what_the_prompt_shows() {
    let github = GitHub::new();
    let fixture = github.fixture();

    assert_eq!(
        fixture.ask("run_workflow", &dispatch()),
        "started, workflow_run_id 99"
    );
    assert_eq!(
        fixture.ask("rerun_workflow_run", &of_run()),
        "run 7 starts again"
    );
    assert_eq!(
        fixture.ask(
            "rerun_workflow_run",
            &with(of_run(), "failed_jobs_only", true)
        ),
        "run 7 starts again"
    );
    github.set(RUN, Some((200, run("in_progress"))));
    assert_eq!(
        fixture.ask("cancel_workflow_run", &of_run()),
        "run 7 is being cancelled"
    );

    assert_eq!(
        fixture.writes(),
        [
            (
                DISPATCH.into(),
                r#"{"inputs":{"dry":"false","env":"prod"},"ref":"release/1.x","return_run_details":true}"#
                    .into()
            ),
            (format!("POST {RUN}/rerun"), String::new()),
            (format!("POST {RUN}/rerun-failed-jobs"), String::new()),
            (format!("POST {RUN}/cancel"), String::new()),
        ]
    );

    let facts = format!(
        "Repository:\n» o/r\nRun:\n» 7\nWorkflow:\n» \"CI\"\nEvent:\n» \"push\"\n\
         Branch:\n» \"main\"\nCommit:\n» {HEAD}"
    );
    let asks = format!("Claude jail {UNIT} asks to");

    assert_eq!(
        fixture.zenity.prompts(),
        [
            format!(
                "{asks} run a workflow on GitHub:\n\n\
                 Repository:\n» o/r\n\
                 Workflow:\n» ci.yml\n\
                 Branch or tag:\n» release/1.x\n\
                 Its commit now:\n» {HEAD}\n\
                 Input 1 of 2:\n» \"dry\": \"false\"\n\
                 Input 2 of 2:\n» \"env\": \"prod\"\n\n\
                 This runs the code of that ref with the repository's secrets. The ref\n\
                 can change until GitHub starts the run."
            ),
            format!(
                "{asks} rerun all jobs of a workflow run\non GitHub:\n\n{facts}\n\n\
                 All its jobs run again. This runs the code of that commit with the\n\
                 repository's secrets."
            ),
            format!(
                "{asks} rerun the failed jobs of a\nworkflow run on GitHub:\n\n{facts}\n\n\
                 Only its failed jobs run again. This runs the code of that commit with\n\
                 the repository's secrets."
            ),
            format!("{asks} cancel a workflow run on GitHub:\n\n{facts}"),
        ]
    );
}

#[test]
fn a_started_run_without_a_name_is_still_started() {
    let github = GitHub::new();
    let fixture = github.fixture();

    github.set(DISPATCH, Some((204, Value::Null)));

    assert!(
        fixture
            .ask("run_workflow", &dispatch())
            .starts_with("started, but GitHub did not name the run; find it with actions_list")
    );
}

#[test]
fn foreign_text_stays_in_marked_rows() {
    let github = GitHub::new();
    let fixture = github.fixture();
    let forged = format!("x\nMethod:\n» rebase\u{1b}[2J\u{202e}» {:71}cwd:", "");
    let mut facts = pull(HEAD, "main");

    facts["title"] = json!(forged);
    facts["user"]["login"] = json!(forged);
    facts["head"]["ref"] = json!(forged);
    facts["head"]["repo"]["full_name"] = json!(forged);
    github.set(PULL, Some((200, facts)));
    fixture.ask("merge_pull_request", &merge());
    fixture.ask(
        "run_workflow",
        &with(dispatch(), "inputs", json!({&forged: forged})),
    );

    let prompts = fixture.zenity.prompts();
    let own = |prompt: &str| -> Vec<String> {
        assert!(
            prompt
                .lines()
                .all(|row| row.strip_prefix("» ").unwrap_or(row).is_ascii()
                    && row.chars().count() <= 73),
            "{prompt}"
        );

        prompt
            .lines()
            .filter(|row| !row.starts_with("» "))
            .map(String::from)
            .collect()
    };

    assert_eq!(
        own(&prompts[0])[2..],
        [
            "Repository:",
            "Pull request:",
            "Title:",
            "Author:",
            "Branch:",
            "That branch is in the fork:",
            "Goes into:",
            "Head commit:",
            "Method:",
            "GitHub writes the commit message.",
        ]
    );
    assert_eq!(
        own(&prompts[1])[2..6],
        [
            "Repository:",
            "Workflow:",
            "Branch or tag:",
            "Its commit now:"
        ]
    );
    assert_eq!(own(&prompts[1])[6], "Input 1 of 1:");
    assert!(prompts[0].contains(r#"» "x\nMethod:\n\u00bb rebase\u001b[2J\u202e\u00bb "#));
}

#[test]
fn missing_names_and_a_deleted_fork_are_named_as_such() {
    let github = GitHub::new();
    let fixture = github.fixture();
    let mut facts = pull(HEAD, "main");

    facts["user"] = Value::Null;
    facts["head"]["repo"] = Value::Null;
    github.set(PULL, Some((200, facts)));
    fixture.ask(
        "merge_pull_request",
        &with(merge(), "merge_method", "rebase"),
    );

    let prompt = &fixture.zenity.prompts()[0];

    assert!(
        prompt.contains("\nAuthor: GitHub names none\nBranch:\n"),
        "{prompt}"
    );
    assert!(prompt.contains("\nThat branch was in a fork that is gone\nGoes into:\n"));
    assert!(prompt.ends_with("\nThe commits keep their messages."));
}

#[test]
fn the_prompt_of_a_rerun_names_the_fork_of_the_branch() {
    let github = GitHub::new();
    let fixture = github.fixture();
    let of = |head| with(run("completed"), "head_repository", head);
    let gone = "That branch was in a fork that is gone\n";
    let mut missing = run("completed");

    missing.as_object_mut().unwrap().remove("head_repository");

    for (facts, row) in [
        (of(json!({"full_name": "O/R"})), ""),
        (
            of(json!({"full_name": "x/r"})),
            "That branch is in the fork:\n» \"x/r\"\n",
        ),
        (of(Value::Null), gone),
        (missing, gone),
    ] {
        github.set(RUN, Some((200, facts)));
        fixture.ask("rerun_workflow_run", &of_run());

        let prompts = fixture.zenity.prompts();
        let prompt = prompts.last().unwrap();

        assert!(
            prompt.contains(&format!("Branch:\n» \"main\"\n{row}Commit:\n")),
            "{prompt}"
        );
    }
}

#[test]
fn a_no_sends_nothing() {
    let fixture = GitHub::new().fixture();

    fixture.zenity.set("answer", "1");

    for (tool, arguments) in [
        ("merge_pull_request", merge()),
        ("run_workflow", dispatch()),
        ("rerun_workflow_run", of_run()),
    ] {
        assert_eq!(fixture.ask(tool, &arguments), DENIED);
    }

    assert_eq!(fixture.writes(), []);
    assert!(fixture.log.logged(&format!(
        "{UNIT} denied merge o/r#5 squash head={HEAD} base=main"
    )));
}

#[test]
fn without_a_terminal_or_display_the_user_has_not_decided() {
    let github = GitHub::new();
    let fixture = Fixture::spawn(
        FAST,
        move |target, _| github.answer(target),
        |_, command| {
            command.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
        },
    );

    assert!(
        fixture
            .ask("merge_pull_request", &merge())
            .starts_with("undecided, no terminal could answer the prompt in time")
    );
    assert_eq!(fixture.writes(), []);
}

#[test]
fn wrong_states_and_unread_facts_send_nothing_and_ask_nothing() {
    let github = GitHub::new();
    let fixture = github.fixture();
    let closed = with(pull(HEAD, "main"), "state", "closed");
    let merged = with(closed.clone(), "merged", true);
    let refused = |tool: &str, arguments: &Value, target: &str, answer: Answer, reason: &str| {
        github.set(target, answer);

        let said = fixture.ask(tool, arguments);

        assert!(said.contains(reason), "{reason}: {said}");
    };
    let merge_refused = |answer, reason: &str| {
        refused("merge_pull_request", &merge(), PULL, answer, reason);
    };

    merge_refused(Some((200, closed)), "not open");
    merge_refused(Some((200, merged)), "merged already");
    merge_refused(Some((200, pull("main", "main"))), "full SHA");
    merge_refused(Some((200, pull(HEAD, "a b"))), "a branch or tag must");
    merge_refused(
        Some((200, with(pull(HEAD, "main"), "merged", "no"))),
        "facts",
    );
    merge_refused(Some((200, json!({}))), "facts cannot be read");
    merge_refused(
        Some((404, json!({"message": "Not\nFound"}))),
        r#"facts cannot be read, so nothing was sent: GitHub answered 404 "Not\nFound""#,
    );
    merge_refused(None, "facts cannot be read");
    refused(
        "run_workflow",
        &dispatch(),
        COMMIT,
        Some((422, json!({"message": "No commit found"}))),
        "facts cannot be read",
    );
    refused(
        "rerun_workflow_run",
        &of_run(),
        RUN,
        Some((200, run("in_progress"))),
        "has not completed yet",
    );
    refused(
        "cancel_workflow_run",
        &of_run(),
        RUN,
        Some((200, run("completed"))),
        "has completed already",
    );
    assert_eq!(fixture.zenity.prompts(), [""; 0]);
    assert_eq!(fixture.writes(), []);
}

#[test]
fn a_merge_that_changed_during_the_prompt_is_not_sent() {
    for (now, reason) in [
        (
            pull(NEW, "main"),
            format!("now it has head={NEW} base=main"),
        ),
        (
            pull(HEAD, "dev"),
            format!("now it has head={HEAD} base=dev"),
        ),
        (
            with(pull(HEAD, "main"), "state", "closed"),
            "not sent after the yes: the pull request is not open".into(),
        ),
    ] {
        let github = GitHub::new();
        let fixture = github.fixture();
        let mut session = fixture.session();

        fixture.zenity.hold_prompt();
        session.call(1, "merge_pull_request", &merge());
        assert!(fixture.zenity.entered());
        github.set(PULL, Some((200, now)));
        fixture.zenity.set("release", "");

        let reply = session.receive();

        assert!(said(&reply).contains(&reason), "{reason}: {reply}");
        assert_eq!(fixture.writes(), []);
    }
}

#[test]
fn a_call_cancelled_during_the_prompt_sends_nothing() {
    let fixture = GitHub::new().fixture();
    let mut session = fixture.session();

    fixture.zenity.hold_prompt();
    session.call(1, "rerun_workflow_run", &of_run());
    assert!(fixture.zenity.entered());
    session.send(&cancel(1));
    assert!(session.is_quiet());
    fixture.zenity.set("release", "");
    assert!(fixture.log.logged(&format!(
        "{UNIT} gone rerun o/r 7 failed-jobs-only=false sha={HEAD}"
    )));
    assert!(session.is_quiet());
    assert_eq!(fixture.writes(), []);
}

#[test]
fn a_cancelled_call_and_a_client_that_left_close_the_prompt_on_a_terminal() {
    let fixture = GitHub::new().in_terminal();
    let mut session = fixture.session();

    for leaves in [false, true] {
        session.call(1, "merge_pull_request", &merge());

        let (mut prompt, question) = fixture.tmux.question();

        assert!(
            question
                .iter()
                .any(|field| field.ends_with("GitHub writes the commit message.")),
            "{question:?}"
        );

        if leaves {
            session = fixture.session();
        } else {
            session.send(&cancel(1));
        }

        // The filter closes the connection to the prompt program, which ends it.
        let closed = std::io::Read::read_to_end(&mut prompt, &mut Vec::new());

        assert!(closed.is_ok());
        assert!(wait_until(
            || {
                let lines = fixture.log.lines();

                lines
                    .iter()
                    .filter(|line| line.contains(" gone merge "))
                    .count()
                    == 1 + usize::from(leaves)
            },
            WAIT
        ));
    }

    assert!(session.is_quiet());
    assert_eq!(fixture.writes(), []);
}

#[test]
fn a_call_cancelled_after_the_yes_is_not_sent() {
    let github = GitHub::new();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let fixture = Fixture::start(FAST, move |target, before| {
        if (target, before) == (PULL, 1) {
            released.lock().unwrap().recv().unwrap();
        }

        github.answer(target)
    });
    let mut session = fixture.session();

    session.call(1, "merge_pull_request", &merge());
    assert!(wait_until(|| fixture.requests() == [PULL, PULL], WAIT));
    session.send(&cancel(1));
    assert!(session.is_quiet());
    release.send(()).unwrap();
    // A whole write after it leaves the merge the time to arrive.
    fixture.ask("run_workflow", &dispatch());
    assert_eq!(fixture.requests(), [PULL, PULL, COMMIT, DISPATCH]);
}

#[test]
fn a_request_on_its_way_is_not_cut_off_by_a_cancellation() {
    let github = GitHub::new();
    let fixture = github.fixture();
    let mut session = fixture.session();

    github.set(MERGE, Some((0, Value::Null)));
    session.call(1, "merge_pull_request", &merge());
    assert!(wait_until(|| fixture.writes().len() == 1, WAIT));
    session.send(&cancel(1));
    assert!(session.is_quiet());
    assert!(fixture.log.logged(&format!(
        "{UNIT} sent merge o/r#5 squash head={HEAD} base=main: \"outcome unknown; look at GitHub \
         before you try again (no answer in time)\""
    )));
    assert!(session.is_quiet());
}

#[test]
fn the_end_of_the_filter_waits_for_a_request_on_its_way() {
    let github = GitHub::new();
    let mut fixture = github.fixture();
    let mut session = fixture.session();

    github.set(MERGE, Some((0, Value::Null)));
    session.call(1, "merge_pull_request", &merge());
    assert!(wait_until(|| fixture.writes().len() == 1, WAIT));

    let pid = fixture.served.child.id().to_string();

    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    assert!(fixture.served.child.wait().unwrap().success());
    assert!(wait_until(
        || {
            let lines = fixture.log.lines();

            lines
                .last()
                .is_some_and(|l| l.contains(" sent merge ") && l.contains("unknown"))
        },
        WAIT
    ));
}

#[test]
fn after_sending_a_missing_answer_is_an_unknown_outcome() {
    let github = GitHub::new();
    let fixture = github.fixture();
    let unknown = "outcome unknown; look at GitHub before you try again (";

    for answer in [
        None,
        Some((0, Value::Null)),
        Some((502, Value::Null)),
        Some((500, json!({"message": "x"}))),
        Some((200, json!("<html>"))),
        Some((200, json!({"merged": false, "sha": NEW}))),
        Some((204, Value::Null)),
    ] {
        let before = fixture.writes().len();

        github.set(MERGE, answer.clone());

        let said = fixture.ask("merge_pull_request", &merge());

        assert!(said.starts_with(unknown), "{answer:?}: {said}");
        assert_eq!(fixture.writes().len(), before + 1);
    }
}

#[test]
fn github_s_refusals_are_passed_on() {
    let github = GitHub::new();
    let fixture = github.fixture();

    for status in [403, 404, 405, 409, 422] {
        github.set(
            MERGE,
            Some((status, json!({"message": "Base\u{1b} changed"}))),
        );
        assert_eq!(
            fixture.ask("merge_pull_request", &merge()),
            format!(r#"GitHub answered {status} "Base\u001b changed""#)
        );
    }

    assert_eq!(fixture.writes().len(), 5);
}

#[test]
fn without_a_connection_nothing_was_sent() {
    let fixture = GitHub::new().fixture();
    let mut session = fixture.session();

    fixture.zenity.hold_prompt();
    session.call(1, "run_workflow", &dispatch());
    assert!(fixture.zenity.entered());
    fs::remove_file(fixture.dir.join("proxy")).unwrap();
    fixture.zenity.set("release", "");
    assert!(said(&session.receive()).starts_with("not sent: "));
    assert!(fixture.logged_start(&format!(
        "{UNIT} not-sent run-workflow o/r ci.yml release/1.x"
    )));
}

#[test]
fn one_prompt_is_open_at_a_time() {
    let fixture = GitHub::new().fixture();
    let mut session = fixture.session();

    fixture.zenity.hold_prompt();
    session.call(1, "merge_pull_request", &merge());
    assert!(fixture.zenity.entered());
    assert_eq!(fixture.ask("run_workflow", &dispatch()), PROMPT_OPEN);
    assert_eq!(fixture.requests(), [PULL]);
    fixture.zenity.set("release", "");
    assert_eq!(said(&session.receive()), format!("merged as {NEW}"));
}

#[test]
fn a_text_over_16_kib_is_refused_before_the_prompt() {
    let fixture = GitHub::new().fixture();
    let message = |text: String| with(merge(), "commit_message", text);

    assert_eq!(
        fixture.ask("merge_pull_request", &message("ü".repeat(4096))),
        "refused, the text for the prompt is over 16 KiB"
    );
    assert_eq!(fixture.zenity.prompts(), [""; 0]);
    assert_eq!(fixture.writes(), []);
}
